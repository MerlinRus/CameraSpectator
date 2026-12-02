//! Deterministic occupancy checks and generated geometry invariants.
use parking::geometry::{intersects, iou, Calibration};
use proptest::prelude::*;
proptest! {
    #[test] fn overlap_is_symmetric(ax in 0u16..1800, ay in 0u16..950, bx in 0u16..1800, by in 0u16..950, w in 1u16..120,h in 1u16..120){
        let rect=|x:u16,y:u16|[x as f32,y as f32,(x+w) as f32,(y+h) as f32];
        let a=rect(ax,ay);let b=rect(bx,by);
        prop_assert_eq!(iou(a,b),iou(b,a));prop_assert!((0.0..=1.0).contains(&iou(a,b)));
        prop_assert_eq!(iou(a,a),1.);
    }
}
#[test]
fn long_open_row_has_a_space_for_each_car_that_fits() {
    let cal = Calibration::load();
    // Channel 12 in daylight: vehicles at both ends, the middle is empty.
    let occupied = [[0., 560., 140., 725.], [1740., 570., 1919., 762.]];
    let spaces = cal.gaps(12, &occupied);
    assert_eq!(spaces.len(), 5);
    for pair in spaces.windows(2) {
        assert!(pair[0][3][0] <= pair[1][0][0] + 0.01);
    }
}
#[test]
fn channel_14_counts_one_or_two_departures_from_an_occupied_row() {
    let cal = Calibration::load();
    // Keep the edge vehicles fixed while removing the two fully visible cars.
    let edges = [[657., 579., 787., 686.], [1832., 569., 1915., 771.]];
    let sedan = [988., 625., 1376., 787.];
    let suv = [1539., 618., 1802., 785.];
    for (parked, expected) in [
        (vec![sedan, suv], 0),
        (vec![suv], 1),
        (vec![sedan], 1),
        (vec![], 2),
    ] {
        let boxes = [edges.as_slice(), &parked].concat();
        assert_eq!(cal.gaps(14, &boxes).len(), expected);
    }
}
#[test]
fn channel_14_ignores_playground_tires_behind_the_row() {
    let cal = Calibration::load();
    let row = &cal.rows[&14][0];
    assert!(!row.contains([1284., 649., 1379., 686.]));
    assert!(row.contains([988., 625., 1376., 787.]));
}
#[test]
fn occupied_row_and_removed_sedan() {
    let cal = Calibration::load();
    let mut boxes = vec![
        [1., 171., 109., 360.],
        [60., 191., 363., 393.],
        [284., 207., 667., 432.],
        [560., 247., 1007., 491.],
        [889., 314., 1335., 569.],
        [1333., 335., 1624., 581.],
        [1627., 385., 1917., 639.],
    ];
    assert!(cal.gaps(8, &boxes).is_empty());
    boxes.remove(4);
    assert!(!cal.rows[&8][0].clearly_full(&boxes));
    assert!(!cal.rows[&8][0].clearly_full(&[]));
    let gaps = cal.gaps(8, &boxes);
    assert_eq!(gaps.len(), 1);
    assert_eq!(
        cal.numbered_gaps(8, &boxes)
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [3]
    );
    boxes.pop(); // The rightmost car at the barrier also leaves.
    assert_eq!(
        cal.numbered_gaps(8, &boxes)
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [1, 3]
    );
    let x = gaps[0].iter().map(|p| p[0]).sum::<f32>() / 4.;
    assert!((889.0..1335.).contains(&x));
}
#[test]
fn overlapping_end_views_keep_the_same_sedan_number() {
    let c = Calibration::load();
    let main = c.numbered_gaps(5, &[[1756., 423., 1918., 547.]]);
    let other = c.numbered_gaps(
        14,
        &[
            [657., 579., 787., 686.],
            [1539., 618., 1802., 785.],
            [1832., 569., 1915., 771.],
        ],
    );
    assert!(main.contains_key(&17) && other.contains_key(&17));
    assert!(c.numbered_gaps(9, &[]).is_empty()); // Overview outside the start of the row.
}
#[test]
fn foreground_spots_clear_independently() {
    let cal = Calibration::load();
    let z = &cal.foreground[&5];
    let b = [
        [152., 620., 668., 1079.],
        [1248., 452., 1795., 865.],
        cal.edge_box,
    ];
    for (removed, zone) in z.iter().enumerate() {
        let others = b
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != removed)
            .map(|(_, b)| *b)
            .collect::<Vec<_>>();
        let gaps = cal.gaps(5, &others);
        assert!(gaps.contains(zone));
        assert!(gaps
            .iter()
            .all(|g| cal.excluded[&5].iter().all(|e| !intersects(g, e))));
    }
}
