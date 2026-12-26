//! HTTPS pack downloader. Uses ureq with rustls. CI tests do not open a socket;
//! they cover the URL policy. The install path still accepts an injected reader.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use vpaint_core::ai_models::{MAX_PACK_BYTES, ModelError, next_https_redirect};

pub(crate) fn download_https(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    timeout: Duration,
    max_bytes: u64,
) -> Result<u64, String> {
    if !url.starts_with("https://") {
        return Err(ModelError::NotHttps.to_string());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .build();
    let mut current = url.to_owned();
    let mut hops = 3u32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ModelError::Cancelled.to_string());
        }
        let response = agent
            .get(&current)
            .call()
            .map_err(|err| format!("HTTPS download failed: {err}"))?;
        let status = response.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .header("location")
                .ok_or_else(|| "redirect without location".to_owned())?
                .to_owned();
            current = next_https_redirect(&location, hops).map_err(|err| err.to_string())?;
            hops -= 1;
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTPS status {status}"));
        }
        let mut reader = response.into_reader();
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let mut file = std::fs::File::create(dest).map_err(|err| err.to_string())?;
        let mut buf = [0u8; 16 * 1024];
        let mut total = 0u64;
        let cap = max_bytes.min(MAX_PACK_BYTES);
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(dest);
                return Err(ModelError::Cancelled.to_string());
            }
            let n = reader.read(&mut buf).map_err(|err| err.to_string())?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > cap {
                let _ = std::fs::remove_file(dest);
                return Err(format!("download exceeded {cap} bytes"));
            }
            file.write_all(&buf[..n]).map_err(|err| err.to_string())?;
        }
        file.sync_all().map_err(|err| err.to_string())?;
        return Ok(total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloader_rejects_http_without_a_socket() {
        let cancel = AtomicBool::new(false);
        let err = download_https(
            "http://example.invalid/pack",
            std::path::Path::new("/tmp/vpaint-should-not-write"),
            &cancel,
            Duration::from_secs(1),
            1024,
        )
        .unwrap_err();
        assert!(err.contains("https"));
    }

    #[test]
    fn tls_agent_builds() {
        let _agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .build();
    }
}
