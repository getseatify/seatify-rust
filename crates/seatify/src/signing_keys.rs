use std::collections::HashMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, ED25519_PUBLIC_KEY_LEN, UnparsedPublicKey};

use crate::Error;

pub(crate) struct SigningKeys(HashMap<String, UnparsedPublicKey<Vec<u8>>>);

impl SigningKeys {
    pub(crate) fn new(encoded_keys: HashMap<String, String>) -> Result<Self, Error> {
        encoded_keys
            .into_iter()
            .map(|(key_id, encoded_key)| match STANDARD.decode(encoded_key) {
                Ok(key) if key.len() == ED25519_PUBLIC_KEY_LEN => {
                    Ok((key_id, UnparsedPublicKey::new(&ED25519, key)))
                }
                _ => Err(Error::InvalidSigningKey { key_id }),
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    pub(crate) fn verify(&self, key_id: &str, message: &[u8], signature: &[u8]) -> bool {
        self.0
            .get(key_id)
            .is_some_and(|key| key.verify(message, signature).is_ok())
    }
}
