//! Authentication backend messages.
//!
//! Parsing only: this module describes what the server asks for. Computing
//! the MD5 or SCRAM response belongs to the connection / authentication layer.

use core::iter::FusedIterator;

use ring_orm_db::{Error, Result};

use super::wire::Cursor;

/// The payload of an `Authentication` backend message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authentication<'a> {
    /// `AuthenticationOk` (code `0`).
    Ok,
    /// `AuthenticationKerberosV5` (code `2`).
    KerberosV5,
    /// `AuthenticationCleartextPassword` (code `3`): send a
    /// `PasswordMessage` containing the password.
    CleartextPassword,
    /// `AuthenticationMD5Password` (code `5`): send an MD5 hashed password
    /// using this four-byte salt.
    Md5Password {
        /// The four salt bytes chosen by the server.
        salt: [u8; 4],
    },
    /// `AuthenticationSCMCredential` (code `6`).
    ScmCredential,
    /// `AuthenticationGSS` (code `7`).
    Gss,
    /// `AuthenticationGSSContinue` (code `8`): continuation bytes.
    GssContinue(&'a [u8]),
    /// `AuthenticationSSPI` (code `9`).
    Sspi,
    /// `AuthenticationSASL` (code `10`): choose one of the advertised
    /// mechanisms and send a `SASLInitialResponse`.
    Sasl(SaslMechanisms<'a>),
    /// `AuthenticationSASLContinue` (code `11`): server challenge bytes.
    SaslContinue(&'a [u8]),
    /// `AuthenticationSASLFinal` (code `12`): server final bytes.
    SaslFinal(&'a [u8]),
    /// An authentication request kind this version of ring-orm does not know.
    ///
    /// The raw payload after the code is preserved for diagnostics so the
    /// connection layer can report an unsupported authentication method
    /// instead of losing the server's response.
    Other {
        /// The authentication request code.
        code: i32,
        /// Bytes after the request code.
        data: &'a [u8],
    },
}

impl<'a> Authentication<'a> {
    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let code = cursor.take_i32("Authentication request code")?;
        let authentication = match code {
            0 => {
                cursor.finish("AuthenticationOk")?;
                Self::Ok
            }
            2 => {
                cursor.finish("AuthenticationKerberosV5")?;
                Self::KerberosV5
            }
            3 => {
                cursor.finish("AuthenticationCleartextPassword")?;
                Self::CleartextPassword
            }
            5 => {
                let salt_bytes = cursor.take(4, "AuthenticationMD5Password salt")?;
                let Ok(salt) = <[u8; 4]>::try_from(salt_bytes) else {
                    return Err(Error::Protocol(
                        "internal error: MD5 salt is not four bytes".into(),
                    ));
                };
                cursor.finish("AuthenticationMD5Password")?;
                Self::Md5Password { salt }
            }
            6 => {
                cursor.finish("AuthenticationSCMCredential")?;
                Self::ScmCredential
            }
            7 => {
                cursor.finish("AuthenticationGSS")?;
                Self::Gss
            }
            8 => Self::GssContinue(cursor.rest()),
            9 => {
                cursor.finish("AuthenticationSSPI")?;
                Self::Sspi
            }
            10 => {
                let mechanisms = SaslMechanisms::parse(cursor.rest())?;
                Self::Sasl(mechanisms)
            }
            11 => Self::SaslContinue(cursor.rest()),
            12 => Self::SaslFinal(cursor.rest()),
            // Unknown codes are preserved rather than rejected: the connection
            // layer can then produce an "unsupported authentication" error
            // that includes what the server actually asked for.
            _ => Self::Other {
                code,
                data: cursor.rest(),
            },
        };
        Ok(authentication)
    }
}

/// The SASL mechanism list advertised by `AuthenticationSASL`.
///
/// The wire representation is a sequence of NUL-terminated names followed by
/// a final empty string. `SaslMechanisms` stores the raw list and iterates
/// over it without allocating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaslMechanisms<'a> {
    raw: &'a [u8],
}

impl<'a> SaslMechanisms<'a> {
    pub(super) fn parse(raw: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(raw);
        loop {
            let mechanism = cursor.take_cstr("SASL mechanism list")?;
            if mechanism.is_empty() {
                break;
            }
        }
        cursor.finish("SASL mechanism list")?;
        Ok(Self { raw })
    }

    /// Iterates over the advertised mechanism names, for example
    /// `"SCRAM-SHA-256"`.
    pub fn iter(&self) -> SaslMechanismsIter<'a> {
        SaslMechanismsIter {
            cursor: Cursor::new(self.raw),
        }
    }

    /// Returns the raw mechanism list, including the terminating empty
    /// string.
    pub fn as_bytes(&self) -> &'a [u8] {
        self.raw
    }

    /// Returns `true` when the server advertised no mechanisms.
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

/// Iterator over the SASL mechanism names in [`SaslMechanisms`].
#[derive(Debug, Clone, Copy)]
pub struct SaslMechanismsIter<'a> {
    cursor: Cursor<'a>,
}

impl<'a> Iterator for SaslMechanismsIter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        let mechanism = self.cursor.take_cstr("SASL mechanism").ok()?;
        if mechanism.is_empty() {
            None
        } else {
            Some(mechanism)
        }
    }
}

impl FusedIterator for SaslMechanismsIter<'_> {}
