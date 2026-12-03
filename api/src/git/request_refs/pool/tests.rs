use super::*;
use std::collections::VecDeque;

fn listings(script: &[&[&'static str]]) -> VecDeque<Vec<&'static str>> {
    script.iter().map(|listed| listed.to_vec()).collect()
}

#[tokio::test]
async fn a_pack_swapped_mid_read_installs_its_replacement_on_the_next_listing() {
    let mut listed = listings(&[&["pack-1", "pack-2"], &["compacted"], &[]]);
    let mut installs = Vec::new();

    let installed = catch_up_within_listings(
        || {
            let next = listed.pop_front().unwrap_or_default();
            async move { Ok(next) }.boxed()
        },
        |needed| {
            let swapped = needed.iter().filter(|pack| **pack != "pack-2").count();
            installs.push(needed);
            async move { Ok(swapped) }.boxed()
        },
    )
    .await
    .unwrap();

    assert_eq!(installed, 2);
    assert_eq!(installs, [vec!["pack-1", "pack-2"], vec!["compacted"]]);
    assert!(listed.is_empty());
}

#[tokio::test]
async fn heads_still_missing_after_every_listing_report_exhaustion() {
    let mut listings_made = 0;
    let mut installs = 0;

    let exhausted = catch_up_within_listings(
        || {
            listings_made += 1;
            async { Ok(vec!["retired"]) }.boxed()
        },
        |_| {
            installs += 1;
            async { Ok(0) }.boxed()
        },
    )
    .await
    .unwrap_err();

    assert_eq!(exhausted.operator_diagnostic(), MISSING_POOL_HEADS);
    assert_eq!(
        (listings_made, installs),
        (MAX_POOL_LISTINGS + 1, MAX_POOL_LISTINGS)
    );
}

#[tokio::test]
async fn heads_installed_by_the_last_allowed_listing_settle_without_error() {
    let mut listed = listings(&[&["a"], &["b"], &["c"], &[]]);

    let installed = catch_up_within_listings(
        || {
            let next = listed.pop_front().unwrap_or_default();
            async move { Ok(next) }.boxed()
        },
        |needed| {
            let count = needed.len();
            async move { Ok(count) }.boxed()
        },
    )
    .await
    .unwrap();

    assert_eq!(installed, 3);
}
