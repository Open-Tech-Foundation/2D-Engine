//! `DashPattern`: inline up to four lengths, on the heap beyond (D-83).

use otf_2d_engine_scene::{Dash, DashPattern};
use otf_2d_engine_testing::alloc::{CountingAllocator, measure};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator::new();

#[test]
fn reads_back_exactly_what_it_was_given_at_every_length() {
    for len in 0..=9 {
        let lengths: Vec<f32> = (0..len).map(|i| i as f32 * 1.5 + 0.25).collect();
        let pattern = DashPattern::from_slice(&lengths);
        assert_eq!(pattern.as_slice(), &lengths[..], "length {len}");
        assert_eq!(&*pattern, &lengths[..], "deref, length {len}");
        assert_eq!(pattern.len(), len);
        assert_eq!(
            pattern.spilled(),
            len > DashPattern::INLINE,
            "length {len} stored in the wrong place"
        );
    }
}

#[test]
fn up_to_four_lengths_allocate_nothing() {
    let lengths = [4.0, 2.0, 1.0, 2.0];
    let (_, warm) = measure(|| DashPattern::from_slice(&[9.0; 8]));
    assert!(
        warm.acquisitions() > 0,
        "the counting allocator is not installed"
    );
    for len in 0..=DashPattern::INLINE {
        let (pattern, counts) = measure(|| DashPattern::from_slice(&lengths[..len]));
        assert_eq!(counts.acquisitions(), 0, "{len} lengths allocated");
        assert_eq!(pattern.len(), len);
    }
    let (_, cloned) = measure(|| Dash::new(&lengths, 1.0).clone());
    assert_eq!(cloned.acquisitions(), 0, "cloning an inline dash allocated");
}

#[test]
fn equality_and_debug_ignore_how_it_is_stored() {
    let a = DashPattern::from_slice(&[3.0, 1.0]);
    let b = DashPattern::from(&[3.0, 1.0][..]);
    assert_eq!(a, b);
    assert_ne!(a, DashPattern::from_slice(&[3.0, 1.0, 0.0]));
    assert_eq!(format!("{a:?}"), "[3.0, 1.0]");
    let long = DashPattern::from_slice(&[1.0; 6]);
    assert_eq!(long, long.clone());
    assert_eq!(format!("{long:?}"), format!("{:?}", [1.0f32; 6]));
    assert_eq!(DashPattern::default().as_slice(), &[] as &[f32]);
    assert_eq!(Dash::default().pattern, DashPattern::default());
}

#[test]
fn degenerate_patterns_are_still_recognised() {
    assert!(Dash::new(&[], 0.0).is_degenerate());
    assert!(Dash::new(&[0.0, 0.0], 0.0).is_degenerate());
    assert!(Dash::new(&[2.0, -1.0], 0.0).is_degenerate());
    assert!(!Dash::new(&[2.0, 1.0], 0.0).is_degenerate());
    assert!(!Dash::new(&[1.0, 0.0, 0.0, 0.0, 0.0, 2.0], 0.0).is_degenerate());
}
