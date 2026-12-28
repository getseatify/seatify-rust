use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::rand::{SecureRandom, SystemRandom};

pub(crate) fn random_text() -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "the system returned no random bytes")?;

    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
