//! Linux (Ubuntu): the start window's form and messages, shown with zenity,
//! the desktop's own dialog tool (part of the Ubuntu desktop), so they look
//! native and work on Wayland.
//!
//! zenity can't fill in a box, so a box that has a value (the PIN saved for
//! a computer, say) says so in its label, and leaving it empty keeps that
//! value. The address is a list of the computers used before, plus a box
//! for a new one.

use super::{Choice, Form};
use std::process::{Command, Stdio};

/// Between the values zenity prints (never typed by anyone).
const SEP: &str = "\u{1f}";
/// The list entry for "not one of these".
const OTHER: &str = "Another computer (type its address below)";
/// Added to a list entry whose PIN is saved (zenity can't show dots in a
/// box, so the list says it instead).
const SAVED: &str = " \u{b7} PIN saved";

/// The list entry as shown: its label, marked if its PIN is saved.
fn shown_choice(form: &Form, choice: &str) -> String {
    let saved = form
        .recent
        .iter()
        .any(|e| e.label() == choice && !e.pin.is_empty());
    if saved {
        format!("{choice}{SAVED}")
    } else {
        choice.to_string()
    }
}

/// Escapes text for zenity's markup.
fn markup(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Runs zenity. None if it isn't installed; else whether OK was clicked,
/// and what it printed.
fn zenity(args: &[String]) -> Option<(bool, String)> {
    let mut cmd = Command::new("zenity");
    // zenity refuses non-ASCII text (the "·" in the version line, a name)
    // unless the locale is UTF-8, which a bare session may not set.
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
        .to_ascii_uppercase();
    if !locale.contains("UTF-8") && !locale.contains("UTF8") {
        cmd.env("LC_ALL", "C.UTF-8");
    }
    let out = cmd
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Some((
        out.status.success(),
        text.trim_end_matches('\n').to_string(),
    ))
}

/// Whether the dialogs can be shown (zenity is there).
pub fn available() -> bool {
    Command::new("zenity")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The choices in the address list: the given address first (zenity
/// selects the first one), then the other computers used before, then
/// "another computer".
fn address_choices(form: &Form, current: &str) -> Vec<String> {
    let mut list = Vec::new();
    let current_label = form
        .recent
        .iter()
        .find(|e| e.address == current || e.label() == current)
        .map_or_else(|| current.to_string(), |e| e.label());
    if !current_label.is_empty() {
        list.push(current_label);
    }
    for e in form.recent {
        let l = e.label();
        if !list.contains(&l) {
            list.push(l);
        }
    }
    list.push(OTHER.to_string());
    list
}

pub fn form(form: &Form) -> Choice<Vec<String>> {
    let mut text = format!("<b>{}</b>\n\n{}", markup(form.heading), markup(form.intro));
    if let Some(e) = form.error {
        text += &format!(
            "\n\n<span foreground=\"#c0392b\"><b>{}</b></span>",
            markup(e)
        );
    }
    text += &format!("\n\n<small>{}</small>", markup(&lanr_proto::about_line()));
    let mut args = vec![
        "--forms".to_string(),
        format!("--title={}", form.window_title),
        format!("--text={text}"),
        format!("--separator={SEP}"),
        format!("--ok-label={}", form.ok),
        "--cancel-label=Quit".to_string(),
    ];
    if !form.switch.is_empty() {
        args.push(format!("--extra-button={}", form.switch));
    }
    // The Connect form's address: a list plus a box for a new one.
    let list = !form.recent.is_empty()
        || form
            .fields
            .first()
            .is_some_and(|f| !f.secret && !f.value.is_empty());
    let list = list && form.fields.len() > 1;
    let choices = if list {
        address_choices(form, form.fields[0].value)
    } else {
        Vec::new()
    };
    for (i, f) in form.fields.iter().enumerate() {
        let label = f.label.trim_end_matches(':');
        // The short form: "Name for it (optional, ...)" -> "Name for it".
        let short = label.split(" (").next().unwrap_or(label);
        if i == 0 && list {
            args.push(format!("--add-combo={label}"));
            let shown: Vec<String> = choices.iter().map(|c| shown_choice(form, c)).collect();
            args.push(format!("--combo-values={}", shown.join("|")));
            args.push("--add-entry=Or type an address".to_string());
        } else if f.secret {
            let label = if f.value.is_empty() {
                label.to_string()
            } else {
                format!("{short}: saved \u{2713} (leave empty to use it)")
            };
            args.push(format!("--add-password={label}"));
        } else {
            let label = if f.value.is_empty() {
                label.to_string()
            } else {
                format!("{short} (now \"{}\"; empty keeps it)", f.value)
            };
            args.push(format!("--add-entry={label}"));
        }
    }
    let Some((ok, out)) = zenity(&args) else {
        show_error("lan-remote needs zenity to show its windows: sudo apt install zenity");
        return Choice::Quit;
    };
    if !ok {
        // The extra button prints its label; Quit and closing print nothing.
        return if !form.switch.is_empty() && out == form.switch {
            Choice::Switch
        } else {
            Choice::Quit
        };
    }
    let mut parts: Vec<String> = out.split(SEP).map(str::to_string).collect();
    if list {
        // [picked, typed, ...rest] -> [address, ...rest]
        let picked = parts.first().cloned().unwrap_or_default();
        let picked = picked.strip_suffix(SAVED).unwrap_or(&picked).to_string();
        let typed = parts
            .get(1)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let address = if !typed.is_empty() {
            typed
        } else if picked != OTHER {
            picked
        } else {
            String::new()
        };
        parts.drain(..parts.len().min(2));
        parts.insert(0, address);
    }
    parts.resize(form.fields.len(), String::new());
    // An empty box keeps its value, but only for the computer it belongs
    // to: picking another one from the list starts from that one's own.
    let same_computer = !list || parts[0] == choices.first().cloned().unwrap_or_default();
    for (i, f) in form.fields.iter().enumerate().skip(1) {
        if parts[i].is_empty() && same_computer {
            parts[i] = f.value.to_string();
        }
    }
    Choice::Go(parts)
}

fn message(kind: &str, msg: &str) {
    let shown = zenity(&[
        format!("--{kind}"),
        "--title=lan-remote".to_string(),
        format!("--text={}", markup(msg)),
    ]);
    if shown.is_none() {
        eprintln!("{msg}");
    }
}

pub fn show_error(msg: &str) {
    message("error", msg)
}

pub fn show_info(msg: &str) {
    message("info", msg)
}
