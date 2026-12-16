const SERVICE: &str = "freefall";


pub fn set_api_key(preset: &str, key: &str) -> anyhow::Result<()> {
    let entry = keyring::Entry::new(SERVICE, preset)?;
    entry.set_password(key)?;
    Ok(())
}

pub fn get_api_key(preset: &str) -> anyhow::Result<Option<String>> {
    let entry = keyring::Entry::new(SERVICE, preset)?;
    match entry.get_password() {
        Ok(v) => Ok(Some(v)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn clear_api_key(preset: &str) -> anyhow::Result<()> {
    let entry = keyring::Entry::new(SERVICE, preset)?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn has_api_key(preset: &str) -> bool {
    matches!(get_api_key(preset), Ok(Some(_)))
}