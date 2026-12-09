use std::collections::BTreeSet;
use std::path::Path;

use pathfinder_geometry::vector::vec2f;

use super::*;

fn numbers(values: &[u32]) -> BTreeSet<u32> {
    values.iter().copied().collect()
}

fn store_with_pending(count: usize, visible_at_capture: &[u32]) -> AgentImageStore {
    let mut store = AgentImageStore::default();
    for _ in 0..count {
        let slot = store.next_free_slot();
        store.add_pending(slot, vec2f(10., 10.), numbers(visible_at_capture));
    }
    store
}

#[test]
fn parses_token_numbers() {
    let text = "> look at [Image #1] and [Image #12]\n[Image #3]";
    assert_eq!(
        image_token_numbers(text).collect::<Vec<_>>(),
        vec![1, 12, 3]
    );
}

#[test]
fn ignores_malformed_tokens() {
    let text = "[Image #] [Image #x] [Image #4 [Image #5x] [image #6] [Image #7]";
    assert_eq!(image_token_numbers(text).collect::<Vec<_>>(), vec![7]);
}

#[test]
fn finds_token_at_column() {
    let row = "> see [Image #10] now";
    let token = ImageToken {
        number: 10,
        start_col: 6,
        end_col: 16,
    };
    assert_eq!(image_token_at_column(row, 6), Some(token));
    assert_eq!(image_token_at_column(row, 16), Some(token));
    assert_eq!(image_token_at_column(row, 5), None);
    assert_eq!(image_token_at_column(row, 17), None);
}

#[test]
fn token_columns_account_for_wide_characters() {
    // Each CJK character occupies two grid columns.
    let row = "日本 [Image #2]";
    let token = image_token_at_column(row, 5).expect("token should be found");
    assert_eq!(token.start_col, 5);
    assert_eq!(token.end_col, 14);
    assert_eq!(image_token_at_column(row, 4), None);
}

#[test]
fn binds_single_paste_to_largest_new_number() {
    let mut store = store_with_pending(1, &[1]);
    store.bind_visible(&numbers(&[1, 2, 3]));
    assert!(store.image(3).is_some());
    assert!(store.image(2).is_none());
    assert!(store.image(1).is_none());
}

#[test]
fn binds_multiple_pastes_in_order() {
    let mut store = store_with_pending(2, &[]);
    let first_slot = store.pending[0].image.slot;
    let second_slot = store.pending[1].image.slot;
    store.bind_visible(&numbers(&[11, 12]));
    assert_eq!(store.image(11).map(|image| image.slot), Some(first_slot));
    assert_eq!(store.image(12).map(|image| image.slot), Some(second_slot));
}

#[test]
fn binds_oldest_paste_when_only_one_number_is_visible() {
    let mut store = store_with_pending(2, &[]);
    let first_slot = store.pending[0].image.slot;
    store.bind_visible(&numbers(&[4]));
    assert_eq!(store.image(4).map(|image| image.slot), Some(first_slot));
    assert_eq!(store.pending.len(), 1);
}

#[test]
fn nothing_binds_when_no_new_numbers_are_visible() {
    let mut store = store_with_pending(1, &[1, 2]);
    store.bind_visible(&numbers(&[]));
    store.bind_visible(&numbers(&[1, 2]));
    assert!(!store.has_bound_images());
    assert_eq!(store.pending.len(), 1);
}

#[test]
fn already_bound_numbers_are_skipped() {
    let mut store = store_with_pending(1, &[]);
    store.bind_visible(&numbers(&[1]));
    let slot = store.next_free_slot();
    store.add_pending(slot, vec2f(5., 5.), numbers(&[]));
    store.bind_visible(&numbers(&[1, 2]));
    assert_eq!(store.image(2).map(|image| image.slot), Some(slot));
    assert_ne!(store.image(1).map(|image| image.slot), Some(slot));
}

#[test]
fn pending_images_expire_after_scan_budget() {
    let mut store = store_with_pending(1, &[]);
    let mut scans = 1;
    while store.finish_scan() {
        scans += 1;
    }
    assert_eq!(scans, MAX_SCANS);
    assert!(store.pending.is_empty());
    assert!(!store.finish_scan());
}

#[test]
fn bound_images_are_capped_and_slots_reused() {
    let mut store = AgentImageStore::default();
    for number in 1..=(MAX_BOUND_IMAGES as u32 + 5) {
        let slot = store.next_free_slot();
        store.add_pending(slot, vec2f(1., 1.), BTreeSet::new());
        store.bind_visible(&numbers(&[number]));
    }
    assert_eq!(store.bound.len(), MAX_BOUND_IMAGES);
    assert!(store.image(1).is_none());
    assert!(store.image(MAX_BOUND_IMAGES as u32 + 5).is_some());
    assert!(store.next_free_slot() <= MAX_BOUND_IMAGES);
}

#[test]
fn fit_within_preserves_aspect_ratio() {
    let max = vec2f(320., 240.);
    assert_eq!(fit_within(vec2f(640., 240.), max), vec2f(320., 120.));
    assert_eq!(fit_within(vec2f(100., 480.), max), vec2f(50., 240.));
    assert_eq!(fit_within(vec2f(100., 50.), max), vec2f(100., 50.));
    assert_eq!(fit_within(vec2f(0., 50.), max), max);
}

#[test]
fn classifies_previewable_files() {
    assert_eq!(
        file_preview_kind(Path::new("/tmp/shot.PNG")),
        Some(FilePreviewKind::Image)
    );
    assert_eq!(file_preview_kind(Path::new("/tmp/notes.txt")), None);
    assert_eq!(file_preview_kind(Path::new("/tmp/Makefile")), None);
    let expected_pdf = cfg!(target_os = "macos").then_some(FilePreviewKind::QuickLookThumbnail);
    assert_eq!(
        file_preview_kind(Path::new("/tmp/report.pdf")),
        expected_pdf
    );
}
