//! When an unanswered message is sent again (docs/delivery-contract.md, section 5). Every retry carries
//! the id the first attempt had, so the gateway answers a repeat with the original receipt.
use std::time::Duration;

/// What the request timer answers with when the gateway stayed silent.
pub const UNANSWERED: &str = "Gateway did not answer";

/// Failures that pass by themselves. Anything else needs the person.
pub fn retryable(reason: &str) -> bool {
    matches!(
        reason,
        "queue full" | "runtime draining" | "storage unavailable"
    ) || reason.starts_with(UNANSWERED)
}

/// 1, 2, 4, 8, then 15 seconds, less up to a quarter so many chats do not retry together.
pub fn retry_delay(attempt: u8, jitter: u8) -> Duration {
    let base = [1_000, 2_000, 4_000, 8_000, 15_000][usize::from(attempt.min(4))];
    Duration::from_millis(base - base * u64::from(jitter) / 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_failures_that_pass_by_themselves_are_retried() {
        for reason in [
            "queue full",
            "runtime draining",
            "storage unavailable",
            "Gateway did not answer session.steer",
        ] {
            assert!(retryable(reason), "{reason}");
        }
        for reason in [
            "admission conflict",
            "invalid params",
            "permission denied",
            "not found",
        ] {
            assert!(!retryable(reason), "{reason}");
        }
    }

    #[test]
    fn the_delay_grows_to_fifteen_seconds_and_stays_there() {
        let steps: Vec<_> = (0..7)
            .map(|attempt| retry_delay(attempt, 0).as_secs())
            .collect();
        assert_eq!(steps, [1, 2, 4, 8, 15, 15, 15]);
        assert!(retry_delay(4, 255) >= Duration::from_secs(11));
    }
}
