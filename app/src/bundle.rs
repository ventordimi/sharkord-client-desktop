//! The file everything is carried over in: to another device and as a backup.
//! The app for Android writes and reads the same, see `Bundle.kt` there.
//!
//! After a head it is parts of a megabyte, each sealed with AES-256-GCM. What is
//! inside are files, one after the other: the length of the name in two bytes, the
//! name, the length of the content in eight, the content. An empty name is the end.
//! The key is random when a QR code carries it, and made of a password otherwise.

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{digest, pbkdf2};
use std::io::{self, ErrorKind, Read, Write};
use std::num::NonZeroU32;

const MAGIC: &[u8] = b"SHARKORD1\n";
const SALT: usize = 16;
const PART: usize = 1024 * 1024;
const TAG: usize = 16;
const ROUNDS: u32 = 300_000;
const MAX_NAME: usize = 1024;

pub type Key = [u8; 32];

pub enum Secret<'a> {
    Key(&'a Key),
    Password(&'a str),
}

impl Secret<'_> {
    fn mode(&self) -> u8 {
        match self {
            Secret::Key(_) => 0,
            Secret::Password(_) => 1,
        }
    }

    fn sealer(&self, salt: &[u8]) -> io::Result<LessSafeKey> {
        let key = match self {
            Secret::Key(key) => **key,
            Secret::Password(password) => {
                let mut key = Key::default();
                let rounds = NonZeroU32::new(ROUNDS).unwrap_or(NonZeroU32::MIN);

                pbkdf2::derive(
                    pbkdf2::PBKDF2_HMAC_SHA256,
                    rounds,
                    salt,
                    password.as_bytes(),
                    &mut key,
                );

                key
            }
        };

        UnboundKey::new(&AES_256_GCM, &key)
            .map(LessSafeKey::new)
            .map_err(|_| broken())
    }
}

fn broken() -> io::Error {
    ErrorKind::InvalidData.into()
}

pub fn random<const LENGTH: usize>() -> io::Result<[u8; LENGTH]> {
    let mut bytes = [0; LENGTH];

    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io::Error::other("no randomness"))?;

    Ok(bytes)
}

/// What the two devices know each other by, without the key itself on the way.
pub fn token(key: &Key) -> String {
    let mut text = key.to_vec();

    text.extend(b"path");

    digest::digest(&digest::SHA256, &text).as_ref()[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every part has its number, so none can be left out or moved.
fn nonce(number: u64) -> Nonce {
    let mut bytes = [0; NONCE_LEN];

    bytes[NONCE_LEN - 8..].copy_from_slice(&number.to_be_bytes());

    Nonce::assume_unique_for_key(bytes)
}

pub struct Writer<W: Write> {
    output: W,
    key: LessSafeKey,
    buffer: Vec<u8>,
    number: u64,
}

impl<W: Write> Writer<W> {
    pub fn new(mut output: W, secret: &Secret) -> io::Result<Self> {
        let salt: [u8; SALT] = random()?;

        output.write_all(MAGIC)?;
        output.write_all(&[secret.mode()])?;
        output.write_all(&salt)?;

        Ok(Writer {
            output,
            key: secret.sealer(&salt)?,
            buffer: Vec::with_capacity(PART + TAG),
            number: 0,
        })
    }

    fn seal(&mut self, is_last: bool) -> io::Result<()> {
        let mut part = std::mem::replace(&mut self.buffer, Vec::with_capacity(PART + TAG));
        let mark = [u8::from(is_last)];

        self.key
            .seal_in_place_append_tag(nonce(self.number), Aad::from(mark), &mut part)
            .map_err(|_| broken())?;
        self.number += 1;
        self.output.write_all(&mark)?;
        self.output.write_all(&(part.len() as u32).to_be_bytes())?;
        self.output.write_all(&part)
    }

    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.buffer.len() == PART {
                self.seal(false)?;
            }

            let (now, later) = bytes.split_at(bytes.len().min(PART - self.buffer.len()));

            self.buffer.extend(now);
            bytes = later;
        }

        Ok(())
    }

    /// `content` has to have at least `size` bytes, a file may have grown meanwhile.
    pub fn add(&mut self, name: &str, size: u64, content: impl Read) -> io::Result<()> {
        self.put(&(name.len() as u16).to_be_bytes())?;
        self.put(name.as_bytes())?;
        self.put(&size.to_be_bytes())?;

        let mut content = content.take(size);
        let mut left = size;
        let mut buffer = vec![0; 64 * 1024];

        while left > 0 {
            let count = content.read(&mut buffer)?;

            if count == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }

            self.put(&buffer[..count])?;
            left -= count as u64;
        }

        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        self.put(&0u16.to_be_bytes())?;
        self.seal(true)?;
        self.output.flush()?;

        Ok(self.output)
    }
}

/// What was sealed, as one stream.
struct Opened<R: Read> {
    input: R,
    key: LessSafeKey,
    part: Vec<u8>,
    place: usize,
    number: u64,
    is_over: bool,
}

impl<R: Read> Read for Opened<R> {
    fn read(&mut self, target: &mut [u8]) -> io::Result<usize> {
        while self.place == self.part.len() {
            if self.is_over {
                return Ok(0);
            }

            let mut head = [0; 5];

            self.input.read_exact(&mut head)?;

            let [mark, length @ ..] = head;
            let length = u32::from_be_bytes(length) as usize;

            if mark > 1 || !(TAG..=PART + TAG).contains(&length) {
                return Err(broken());
            }

            let mut part = vec![0; length];

            self.input.read_exact(&mut part)?;

            let opened = self
                .key
                .open_in_place(nonce(self.number), Aad::from([mark]), &mut part)
                .map_err(|_| broken())?
                .len();

            part.truncate(opened);
            self.part = part;
            self.place = 0;
            self.number += 1;
            self.is_over = mark == 1;
        }

        let count = target.len().min(self.part.len() - self.place);

        target[..count].copy_from_slice(&self.part[self.place..self.place + count]);
        self.place += count;

        Ok(count)
    }
}

pub struct Reader<R: Read>(Opened<R>);

impl<R: Read> Reader<R> {
    /// The wrong password is only told from a broken file by the first part, see `next`.
    pub fn new(mut input: R, secret: &Secret) -> io::Result<Self> {
        let mut head = [0; MAGIC.len() + 1 + SALT];

        input.read_exact(&mut head)?;

        let (magic, rest) = head.split_at(MAGIC.len());

        if magic != MAGIC || rest[0] != secret.mode() {
            return Err(broken());
        }

        Ok(Reader(Opened {
            key: secret.sealer(&rest[1..])?,
            input,
            part: Vec::new(),
            place: 0,
            number: 0,
            is_over: false,
        }))
    }

    /// Hands every file to `take`, which need not read all of it.
    pub fn each(
        mut self,
        mut take: impl FnMut(&str, u64, &mut dyn Read) -> io::Result<()>,
    ) -> io::Result<()> {
        loop {
            let mut length = [0; 2];

            self.0.read_exact(&mut length)?;

            let length = u16::from_be_bytes(length) as usize;

            if length == 0 {
                return Ok(());
            }

            if length > MAX_NAME {
                return Err(broken());
            }

            let mut name = vec![0; length];
            let mut size = [0; 8];

            self.0.read_exact(&mut name)?;
            self.0.read_exact(&mut size)?;

            let name = String::from_utf8(name).map_err(|_| broken())?;
            let size = u64::from_be_bytes(size);
            let mut content = (&mut self.0).take(size);

            take(&name, size, &mut content)?;
            io::copy(&mut content, &mut io::sink())?;

            if content.limit() > 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(secret: &Secret, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut writer = Writer::new(Vec::new(), secret).unwrap();

        for (name, content) in files {
            writer.add(name, content.len() as u64, &content[..]).unwrap();
        }

        writer.finish().unwrap()
    }

    fn read(secret: &Secret, bytes: &[u8]) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut found = Vec::new();

        Reader::new(bytes, secret)?.each(|name, _, content| {
            let mut all = Vec::new();

            content.read_to_end(&mut all)?;
            found.push((name.to_string(), all));

            Ok(())
        })?;

        Ok(found)
    }

    #[test]
    fn carries_files_and_notices_changes() {
        let key = random().unwrap();
        let large: Vec<u8> = (0..3 * PART + 17).map(|number| number as u8).collect();
        let files = [
            ("data.json", b"{}".to_vec()),
            ("large", large),
            ("empty", Vec::new()),
        ];
        let sealed = write(&Secret::Key(&key), &files);
        let found = read(&Secret::Key(&key), &sealed).unwrap();

        assert_eq!(found.len(), 3);
        assert!(found.iter().zip(&files).all(|((a, b), (c, d))| a == c && b == d));

        let mut changed = sealed.clone();

        changed[2 * PART] ^= 1;
        assert!(read(&Secret::Key(&key), &changed).is_err());
        assert!(read(&Secret::Key(&key), &sealed[..sealed.len() - 40]).is_err());
        assert!(read(&Secret::Key(&random().unwrap()), &sealed).is_err());
        assert!(read(&Secret::Password("x"), &sealed).is_err());
    }

    /// The app for Android has the other half of this test, with the same files.
    #[test]
    fn the_phone_writes_the_same() {
        let secret = Secret::Password("пароль 1");
        let files = [("data.json", "{\"a\":\"ж\"}".into()), ("b", vec![7; PART + 5])];

        if let Some(folder) = std::env::var_os("SHARKORD_BUNDLES").map(std::path::PathBuf::from) {
            std::fs::write(folder.join("desktop"), write(&secret, &files)).unwrap();

            if let Ok(sealed) = std::fs::read(folder.join("phone")) {
                let found = read(&secret, &sealed).unwrap();

                assert!(found.iter().zip(&files).all(|((a, b), (c, d))| a == c && b == d));
                println!("read what the phone wrote");
            }
        }
    }
}
