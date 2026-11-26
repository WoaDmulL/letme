// ruleid: change-log-comment
// added for #12
fn history() {}

// ruleid: change-log-comment
/* fix for PR 40 */
fn more_history() {}

// ruleid: change-log-comment
// fixes #12
fn fixes() {}

// ruleid: change-log-comment
//! added in v0.2
fn version() {}

// ok: change-log-comment
// the compositor drops the first key event of a new virtual keyboard
fn reason() {}

// ok: change-log-comment
// dates changed in ISO-8601 format
fn iso_dates() {}

// ok: change-log-comment
// added in v8 of wl_pointer; older compositors send axis events without it
fn axis() {}

// ruleid: stringly-error
fn parse(text: &str) -> Result<u32, String> {
    text.parse().map_err(|_| text.to_owned())
}

// ruleid: stringly-error
fn open() -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

// ruleid: stringly-error
fn names() -> Result<Vec<String>, &'static str> {
    Ok(Vec::new())
}

// ruleid: stringly-error
fn shared() -> Result<(), Box<dyn Error + Send + Sync>> {
    Ok(())
}

// ok: stringly-error
fn parse_typed(text: &str) -> Result<u32, Error> {
    text.parse().map_err(|_| Error::InvalidCombo(text.to_owned()))
}

// ok: stringly-error
fn pair() -> Result<(u32, String)> {
    Ok((1, String::new()))
}

// ok: stringly-error
fn map() -> Result<HashMap<u32, String>> {
    Ok(HashMap::new())
}
