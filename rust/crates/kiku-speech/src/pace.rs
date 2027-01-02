//! When to decode the next live partial of an open utterance.
//!
//! The first partial of a sentence is not delayed. Later ones wait for the longer of the
//! configured interval and the last decode, so a slow machine spends a bounded share of time
//! in partials, and the wait grows with the open sentence's length: a partial decodes the whole
//! open sentence, so a long sentence costs more per decode. On a machine that keeps up, the
//! caption is not left unchanged for more than [`MAX_PARTIAL_FREEZE`]. New speech is required
//! for a new decode; without it the same audio is never decoded twice.

use std::time::Duration;

/// Longest the live text may sit unchanged while speech continues, on a machine that can decode
/// faster than this (the next decode is counted too).
pub const MAX_PARTIAL_FREEZE: Duration = Duration::from_secs(2);

/// Sentence length at which the wait reaches its full growth (twice the base wait, still capped
/// by [`MAX_PARTIAL_FREEZE`]).
const GROWTH_SECONDS: f64 = 8.0;

/// Shortest wait before the first partial of a sentence is decoded again after an attempt that
/// showed no text. Without it a sentence that opens with noise would decode back to back.
pub const FIRST_RETRY: Duration = Duration::from_millis(250);

/// How long to wait after a partial before starting the next one. `sentence` is how much audio
/// the open window covers (with preroll); the wait grows from 1x the base at the start of a
/// sentence to 2x at [`GROWTH_SECONDS`], never past [`MAX_PARTIAL_FREEZE`] (minus the next
/// decode, counted from its last measured time) while the machine keeps up.
pub fn partial_wait(interval: Duration, last_decode: Duration, sentence: Duration) -> Duration {
    let interval = interval.max(Duration::from_millis(1));
    let base = interval.max(last_decode);
    let growth = 1.0 + (sentence.as_secs_f64() / GROWTH_SECONDS).clamp(0.0, 1.0);
    let grown = base.mul_f64(growth);
    if last_decode <= MAX_PARTIAL_FREEZE {
        // The next visible partial arrives after this wait plus its own decode (about the
        // measured one).
        let cap = (MAX_PARTIAL_FREEZE - last_decode).max(base);
        grown.min(cap)
    } else {
        grown
    }
}

/// The wait of a model with a cheap live decode ([`crate::OfflineTranscriber::steady_partials`]):
/// one partial per interval, counted from start to start, at any sentence length. It rests at
/// least as long as the last decode took, so a slow machine spends at most half a core on partials.
pub fn steady_wait(interval: Duration, last_decode: Duration) -> Duration {
    interval.saturating_sub(last_decode).max(last_decode)
}

/// Whether a new partial decode should start. `since_last` counts from the end of the last decode;
/// `wait` is [`partial_wait`] or [`steady_wait`].
pub fn should_start_partial(
    first_of_sentence: bool,
    new_audio: bool,
    busy: bool,
    since_last: Option<Duration>,
    wait: Duration,
) -> bool {
    if busy || !new_audio {
        return false;
    }
    if first_of_sentence {
        // The interval never delays the first partial of a sentence, but an attempt that produced
        // no text must not be repeated on every audio chunk.
        return since_last.is_none_or(|since| since >= FIRST_RETRY);
    }
    let Some(since) = since_last else {
        return true;
    };
    since >= wait
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_partial_starts_as_soon_as_there_is_new_audio() {
        assert!(should_start_partial(true, true, false, None, Duration::from_secs(1)));
        assert!(!should_start_partial(true, false, false, None, Duration::from_secs(1)));
        assert!(!should_start_partial(true, true, true, None, Duration::from_secs(1)));
    }

    #[test]
    fn a_first_partial_that_showed_no_text_is_not_repeated_at_once() {
        let interval = Duration::from_secs(1);
        assert!(!should_start_partial(true, true, false, Some(Duration::from_millis(60)), partial_wait(interval, Duration::from_millis(60), Duration::ZERO)));
        assert!(should_start_partial(true, true, false, Some(FIRST_RETRY), partial_wait(interval, Duration::from_millis(60), Duration::ZERO)));
        // The interval of later partials still does not apply to the first one.
        assert!(should_start_partial(true, true, false, Some(Duration::from_millis(300)), partial_wait(interval, Duration::from_millis(900), Duration::ZERO)));
    }

    #[test]
    fn later_partials_wait_for_the_interval_and_skip_silence() {
        let interval = Duration::from_secs(1);
        assert!(!should_start_partial(false, true, false, Some(Duration::from_millis(400)), partial_wait(interval, Duration::from_millis(80), Duration::ZERO)));
        assert!(should_start_partial(false, true, false, Some(Duration::from_secs(1)), partial_wait(interval, Duration::from_millis(80), Duration::ZERO)));
        assert!(!should_start_partial(false, false, false, Some(Duration::from_secs(2)), partial_wait(interval, Duration::from_millis(80), Duration::ZERO)));
    }

    #[test]
    fn a_slow_decode_paces_the_next_partial_but_a_normal_one_does_not_freeze_past_two_seconds() {
        assert_eq!(partial_wait(Duration::from_secs(1), Duration::from_millis(200), Duration::ZERO), Duration::from_secs(1));
        assert_eq!(partial_wait(Duration::from_secs(1), Duration::from_millis(1500), Duration::ZERO), Duration::from_millis(1500));
        assert_eq!(partial_wait(Duration::from_secs(1), Duration::from_secs(3), Duration::ZERO), Duration::from_secs(3));
        assert_eq!(partial_wait(Duration::from_millis(500), Duration::from_millis(100), Duration::ZERO), Duration::from_millis(500));
    }

    #[test]
    fn the_wait_grows_with_the_sentence_length_and_never_freezes_past_two_seconds() {
        let interval = Duration::from_secs(1);
        let decode = Duration::from_millis(200);
        let at = |secs: f64| partial_wait(interval, decode, Duration::from_secs_f64(secs));
        assert_eq!(at(0.0), Duration::from_secs(1));
        assert_eq!(at(4.0), Duration::from_millis(1500));
        // 8 s and longer: capped so the next visible partial still arrives within ~2 s.
        assert_eq!(at(8.0), Duration::from_millis(1800));
        assert_eq!(at(15.0), Duration::from_millis(1800));
        // Every restart plus its decode stays within the freeze budget while the decode keeps up.
        for secs in [0.0, 2.0, 4.0, 6.0, 8.0, 15.0] {
            assert!(at(secs) + decode <= MAX_PARTIAL_FREEZE, "froze past the budget at {secs} s");
        }
    }

    #[test]
    fn a_long_sentence_on_a_slow_machine_still_refreshes_after_each_decode() {
        let interval = Duration::from_secs(1);
        let slow = Duration::from_millis(1800);
        let sentence = Duration::from_secs(12);
        assert!(!should_start_partial(false, true, false, Some(Duration::from_millis(1700)), partial_wait(interval, slow, sentence)));
        assert!(should_start_partial(false, true, false, Some(slow), partial_wait(interval, slow, sentence)));
    }

    #[test]
    fn a_steady_model_refreshes_once_per_interval_at_any_length() {
        let interval = Duration::from_secs(1);
        for ms in [20, 100, 400] {
            let decode = Duration::from_millis(ms);
            assert_eq!(steady_wait(interval, decode) + decode, interval);
        }
        // A slow machine rests as long as it decodes.
        assert_eq!(steady_wait(interval, Duration::from_millis(800)), Duration::from_millis(800));
        assert_eq!(steady_wait(interval, Duration::from_secs(3)), Duration::from_secs(3));
    }

    #[test]
    fn a_long_sentence_refreshes_less_often_than_a_short_one() {
        let interval = Duration::from_secs(1);
        let decode = Duration::from_millis(120);
        let since = Some(Duration::from_millis(1200));
        assert!(should_start_partial(false, true, false, since, partial_wait(interval, decode, Duration::from_millis(500))));
        assert!(!should_start_partial(false, true, false, since, partial_wait(interval, decode, Duration::from_secs(8))));
        assert!(should_start_partial(false, true, false, Some(Duration::from_millis(1900)), partial_wait(interval, decode, Duration::from_secs(8))));
    }
}
