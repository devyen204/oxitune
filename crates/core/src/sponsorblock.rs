//! SponsorBlock skip segments.

use serde::{Deserialize, Serialize};

/// A segment of a video to skip, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SkipSegment {
    pub start: f64,
    pub end: f64,
}

/// Sorted, non-overlapping segments for one track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SkipSegments {
    segments: Vec<SkipSegment>,
}

impl SkipSegments {
    pub fn new(mut segments: Vec<SkipSegment>) -> Self {
        segments.retain(|segment| segment.end > segment.start);
        segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut merged: Vec<SkipSegment> = Vec::with_capacity(segments.len());
        for segment in segments {
            match merged.last_mut() {
                Some(last) if segment.start <= last.end => last.end = last.end.max(segment.end),
                _ => merged.push(segment),
            }
        }
        Self { segments: merged }
    }

    pub fn segments(&self) -> &[SkipSegment] {
        &self.segments
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// If `position` (seconds) is inside a segment, return the time to jump to.
    pub fn skip_to(&self, position: f64) -> Option<f64> {
        self.segments
            .iter()
            .find(|segment| position >= segment.start && position < segment.end)
            .map(|segment| segment.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments() -> SkipSegments {
        SkipSegments::new(vec![
            SkipSegment {
                start: 30.0,
                end: 45.0,
            },
            SkipSegment {
                start: 10.0,
                end: 20.0,
            },
            // Invalid segment, dropped.
            SkipSegment {
                start: 60.0,
                end: 60.0,
            },
        ])
    }

    #[test]
    fn sorts_and_drops_invalid_segments() {
        assert_eq!(segments().segments().len(), 2);
        assert_eq!(segments().segments()[0].start, 10.0);
    }

    #[test]
    fn merges_overlapping_and_touching_segments() {
        let merged = SkipSegments::new(vec![
            SkipSegment {
                start: 0.0,
                end: 10.0,
            },
            SkipSegment {
                start: 25.0,
                end: 30.0,
            },
            SkipSegment {
                start: 10.0,
                end: 20.0,
            },
            SkipSegment {
                start: 28.0,
                end: 40.0,
            },
            SkipSegment {
                start: 50.0,
                end: 55.0,
            },
        ]);
        assert_eq!(
            merged.segments(),
            &[
                SkipSegment {
                    start: 0.0,
                    end: 20.0
                },
                SkipSegment {
                    start: 25.0,
                    end: 40.0
                },
                SkipSegment {
                    start: 50.0,
                    end: 55.0
                },
            ]
        );
    }

    #[test]
    fn skips_only_inside_segments() {
        let segments = segments();
        assert_eq!(segments.skip_to(5.0), None);
        assert_eq!(segments.skip_to(10.0), Some(20.0));
        assert_eq!(segments.skip_to(19.9), Some(20.0));
        assert_eq!(segments.skip_to(20.0), None);
        assert_eq!(segments.skip_to(35.0), Some(45.0));
        assert_eq!(segments.skip_to(50.0), None);
    }
}
