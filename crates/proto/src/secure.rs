//! Session encryption.
//!
//! The PIN is never sent. Both sides run SPAKE2 (a password-authenticated
//! key exchange) with a hash of the PIN, which gives them a shared key only
//! if they used the same PIN; someone watching the network learns nothing
//! they could use to guess it offline. From that key, HKDF derives one key
//! per direction, and everything after the handshake travels in
//! ChaCha20-Poly1305 records: `u32 length (LE) + ciphertext + 16-byte tag`,
//! with a per-direction counter as the nonce, so records can't be read,
//! changed, replayed or reordered.

use chacha20poly1305::aead::AeadInPlace;
use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::io::{self, Read, Write};

/// Largest plaintext in one record.
pub const MAX_RECORD: usize = 256 * 1024;
const TAG: usize = 16;

/// SHA-256 of a PIN. This is what both sides feed into the key exchange,
/// and what the unattended service stores instead of the PIN itself.
pub fn pin_secret(pin: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(pin.as_bytes()).into()
}

/// One key per direction.
pub struct Keys {
    pub client_to_server: [u8; 32],
    pub server_to_client: [u8; 32],
}

/// A key exchange in progress.
pub struct Pake(Spake2<Ed25519Group>);

impl Pake {
    /// Starts the exchange. Send the returned bytes to the other side.
    pub fn start(secret: &[u8; 32]) -> (Pake, Vec<u8>) {
        let (s, msg) = Spake2::<Ed25519Group>::start_symmetric(
            &Password::new(secret),
            &Identity::new(b"lan-remote v4"),
        );
        (Pake(s), msg)
    }

    /// Finishes with the other side's bytes. A wrong PIN still "succeeds"
    /// here, with a different key: it shows up as the first record failing
    /// to decrypt.
    pub fn finish(self, theirs: &[u8]) -> io::Result<Keys> {
        let shared = self
            .0
            .finish(theirs)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad key exchange"))?;
        let hk = hkdf::Hkdf::<sha2::Sha256>::new(None, &shared);
        let mut keys = Keys {
            client_to_server: [0; 32],
            server_to_client: [0; 32],
        };
        hk.expand(b"lan-remote c2s", &mut keys.client_to_server)
            .and_then(|_| hk.expand(b"lan-remote s2c", &mut keys.server_to_client))
            .map_err(|_| io::Error::other("hkdf"))?;
        Ok(keys)
    }
}

fn nonce(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[..8].copy_from_slice(&counter.to_le_bytes());
    n.into()
}

/// Encrypts everything written to it. Each `write` becomes one or more
/// records, so wrap it in a `BufWriter` for fewer, larger records.
pub struct SealWriter<W: Write> {
    inner: W,
    cipher: ChaCha20Poly1305,
    counter: u64,
    buf: Vec<u8>,
}

impl<W: Write> SealWriter<W> {
    pub fn new(inner: W, key: &[u8; 32]) -> Self {
        SealWriter {
            inner,
            cipher: ChaCha20Poly1305::new(Key::from_slice(key)),
            counter: 0,
            buf: Vec::new(),
        }
    }
}

impl<W: Write> Write for SealWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        for chunk in data.chunks(MAX_RECORD) {
            self.buf.clear();
            self.buf.extend_from_slice(&[0; 4]);
            self.buf.extend_from_slice(chunk);
            let mut body = self.buf.split_off(4);
            self.cipher
                .encrypt_in_place(&nonce(self.counter), b"", &mut body)
                .map_err(|_| io::Error::other("encrypt failed"))?;
            self.counter += 1;
            self.buf[..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
            self.buf.extend_from_slice(&body);
            self.inner.write_all(&self.buf)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Decrypts records from the other side. A record that fails to decrypt
/// gives an `InvalidData` error whose message is [`DECRYPT_FAILED`].
pub struct OpenReader<R: Read> {
    inner: R,
    cipher: ChaCha20Poly1305,
    counter: u64,
    plain: Vec<u8>,
    pos: usize,
}

/// The error text when a record can't be decrypted (wrong PIN, or tampering).
pub const DECRYPT_FAILED: &str = "could not decrypt (wrong PIN?)";

impl<R: Read> OpenReader<R> {
    pub fn new(inner: R, key: &[u8; 32]) -> Self {
        OpenReader {
            inner,
            cipher: ChaCha20Poly1305::new(Key::from_slice(key)),
            counter: 0,
            plain: Vec::new(),
            pos: 0,
        }
    }

    /// Reads the next record. Ok(false) at a clean end of stream.
    fn fill(&mut self) -> io::Result<bool> {
        let mut len = [0u8; 4];
        let mut got = 0;
        while got < 4 {
            match self.inner.read(&mut len[got..])? {
                0 if got == 0 => return Ok(false),
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => got += n,
            }
        }
        let len = u32::from_le_bytes(len) as usize;
        if !(TAG..=MAX_RECORD + TAG).contains(&len) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, DECRYPT_FAILED));
        }
        self.plain.resize(len, 0);
        self.inner.read_exact(&mut self.plain)?;
        self.cipher
            .decrypt_in_place(&nonce(self.counter), b"", &mut self.plain)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, DECRYPT_FAILED))?;
        self.counter += 1;
        self.pos = 0;
        Ok(true)
    }
}

impl<R: Read> Read for OpenReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.plain.len() {
            if !self.fill()? {
                return Ok(0);
            }
        }
        let n = out.len().min(self.plain.len() - self.pos);
        out[..n].copy_from_slice(&self.plain[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// True if `e` means a record could not be decrypted.
pub fn is_decrypt_error(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::InvalidData && e.to_string() == DECRYPT_FAILED
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str) -> (Keys, Keys) {
        let (pa, ma) = Pake::start(&pin_secret(a));
        let (pb, mb) = Pake::start(&pin_secret(b));
        (pa.finish(&mb).unwrap(), pb.finish(&ma).unwrap())
    }

    #[test]
    fn same_pin_same_keys() {
        let (a, b) = pair("1234", "1234");
        assert_eq!(a.client_to_server, b.client_to_server);
        assert_eq!(a.server_to_client, b.server_to_client);
        assert_ne!(a.client_to_server, a.server_to_client);
    }

    #[test]
    fn records_roundtrip_and_split() {
        let (a, _) = pair("1234", "1234");
        let mut wire = Vec::new();
        let big: Vec<u8> = (0..MAX_RECORD * 2 + 10).map(|i| i as u8).collect();
        {
            let mut w = SealWriter::new(&mut wire, &a.client_to_server);
            w.write_all(b"hello").unwrap();
            w.write_all(&big).unwrap();
        }
        assert!(!wire.windows(5).any(|w| w == b"hello"), "plaintext leaked");
        let mut r = OpenReader::new(wire.as_slice(), &a.client_to_server);
        let mut out = Vec::new();
        r.read_to_end(&mut out).unwrap();
        assert_eq!(&out[..5], b"hello");
        assert_eq!(&out[5..], &big[..]);
    }

    #[test]
    fn wrong_pin_fails_to_decrypt() {
        let (a, b) = pair("1234", "4321");
        let mut wire = Vec::new();
        SealWriter::new(&mut wire, &a.client_to_server)
            .write_all(b"hi")
            .unwrap();
        let e = OpenReader::new(wire.as_slice(), &b.client_to_server)
            .read(&mut [0u8; 8])
            .unwrap_err();
        assert!(is_decrypt_error(&e));
    }

    #[test]
    fn tampering_is_detected() {
        let (a, _) = pair("1234", "1234");
        let mut wire = Vec::new();
        SealWriter::new(&mut wire, &a.client_to_server)
            .write_all(b"move mouse")
            .unwrap();
        wire[6] ^= 1;
        let e = OpenReader::new(wire.as_slice(), &a.client_to_server)
            .read(&mut [0u8; 16])
            .unwrap_err();
        assert!(is_decrypt_error(&e));
    }
}
