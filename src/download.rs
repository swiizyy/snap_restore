use anyhow::{Context, Result};
use log::warn;
use std::time::Duration;

pub async fn download_with_retry(
    url: &str,
    max_retries: u32,
    retry_delay: Duration,
    client: &reqwest::Client,
) -> Result<(Vec<u8>, u64)> {
    for attempt in 1..=max_retries {
        match download_file(client, url).await {
            Ok(result) => return Ok(result),
            Err(e) => {
                if attempt < max_retries {
                    warn!(
                        "Attempt {}/{} failed for {}: {}. Retrying...",
                        attempt, max_retries, url, e
                    );
                    tokio::time::sleep(retry_delay).await;
                } else {
                    return Err(e).context(format!("Failed after {} attempts", max_retries));
                }
            }
        }
    }

    unreachable!()
}

async fn download_file(client: &reqwest::Client, url: &str) -> Result<(Vec<u8>, u64)> {
    let response = client.get(url).send().await?;
    let status = response.status();

    if !status.is_success() {
        anyhow::bail!("HTTP {}: {}", status, url);
    }

    let bytes = response.bytes().await?;
    let size = bytes.len() as u64;

    Ok((bytes.to_vec(), size))
}
