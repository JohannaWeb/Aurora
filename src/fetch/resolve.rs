use std::path::Path;

use url::Url;

use super::FetchError;

pub fn resolve_relative_url(base: &str, relative: &str) -> Result<String, FetchError> {
    if relative.starts_with("data:") {
        return Ok(relative.to_string());
    }
    if let Ok(absolute) = Url::parse(relative) {
        return Ok(absolute.into());
    }

    let base_url = parse_base_url(base)?;
    base_url
        .join(relative)
        .map(String::from)
        .map_err(|_| FetchError::InvalidUrl(format!("cannot resolve {relative:?} against {base:?}")))
}

fn parse_base_url(base: &str) -> Result<Url, FetchError> {
    if let Ok(url) = Url::parse(base) {
        return Ok(url);
    }
    if let Some(raw_path) = base.strip_prefix("file://") {
        let path = Path::new(raw_path);
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(FetchError::Io)?
                .join(path)
        };
        return Url::from_file_path(&absolute)
            .map_err(|_| FetchError::InvalidUrl(base.to_string()));
    }
    Err(FetchError::InvalidUrl(base.to_string()))
}
