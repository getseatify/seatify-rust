use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    digest::{SHA256, digest},
    signature::Ed25519KeyPair,
};
use serde_json::{Value, json};

use crate::LicenseFileAlgorithm;

pub(crate) fn sign_license_file(
    encoded: &str,
    algorithm: LicenseFileAlgorithm,
    key: &Ed25519KeyPair,
    key_id: &str,
) -> String {
    let envelope = json!({
        "enc": encoded,
        "sig": STANDARD.encode(key.sign(format!("license/{encoded}").as_bytes())),
        "alg": match algorithm {
            LicenseFileAlgorithm::Encrypted => "aes-256-gcm+ed25519",
            LicenseFileAlgorithm::Plain => "base64+ed25519",
        },
        "kid": key_id,
    });

    format!(
        "-----BEGIN SEATIFY LICENSE FILE-----\n{}\n-----END SEATIFY LICENSE FILE-----",
        STANDARD.encode(envelope.to_string())
    )
}

pub(crate) fn encrypt_contents(contents: &Value, key_material: &str) -> String {
    let key = digest(&SHA256, key_material.as_bytes());
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key.as_ref()).unwrap());
    let nonce = [1; 12];
    let mut ciphertext = contents.to_string().into_bytes();
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut ciphertext,
        )
        .unwrap();

    [ciphertext.as_slice(), &nonce, tag.as_ref()]
        .map(|part| STANDARD.encode(part))
        .join(".")
}
