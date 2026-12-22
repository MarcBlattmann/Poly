use poly_gdi::gdi::Gdi;
use poly_gdi::region::Rect;

#[test]
fn dc_and_object_churn_reuses_slots_without_unbounded_growth() {
    let mut gdi = Gdi::new();
    assert_eq!(gdi.live_object_count(), 0);

    // Run 600 cycles (well past DEAD_SLOTS = 256) creating DCs, saved DC states,
    // bitmaps, pens, brushes, and regions, selecting them, and deleting in mixed order.
    for cycle in 0u32..600 {
        let dc = gdi.create_compatible_dc(0);
        assert_ne!(dc, 0);

        let bmp = gdi.create_bitmap(8, 8, 32, None);
        let brush = gdi.create_solid_brush(0x0011_2233 + cycle);
        let pen = gdi.create_pen(0, 1, 0x0044_5566 + cycle);
        let rgn = gdi.create_rect_rgn(Rect { left: 0, top: 0, right: 16, bottom: 16 }).unwrap();

        let old_bmp = gdi.select_object(u64::from(dc), u64::from(bmp)).unwrap();
        let old_brush = gdi.select_object(u64::from(dc), u64::from(brush)).unwrap();
        let old_pen = gdi.select_object(u64::from(dc), u64::from(pen)).unwrap();
        assert_ne!(old_bmp, 0);
        assert_ne!(old_brush, 0);
        assert_ne!(old_pen, 0);

        let saved = gdi.save_dc(u64::from(dc));
        assert!(saved > 0);
        let (rgn_kind, rgn_err) = gdi.select_clip_rgn(u64::from(dc), u64::from(rgn));
        assert!(rgn_kind != 0 && rgn_err == 0);

        // Delete while selected into DC (and saved DC) to test deferred deletion on DeleteDC.
        assert!(gdi.delete_object(u64::from(bmp)));
        assert!(gdi.delete_object(u64::from(brush)));
        assert!(gdi.delete_object(u64::from(pen)));
        assert!(gdi.delete_object(u64::from(rgn)));

        // DeleteDC must release the DC and finish pending deletions of all selected objects,
        // while keeping DeadDc slot reusable after DEAD_SLOTS.
        let (ok, err) = gdi.delete_dc(u64::from(dc));
        assert!(ok && err == 0);
        // Immediate second DeleteDC still reports (false, 0) for DeadDc compatibility.
        assert_eq!(gdi.delete_dc(u64::from(dc)), (false, 0));
    }

    assert_eq!(gdi.live_object_count(), 0, "all non-stock GDI objects must be reclaimed");
    // Without the DeadDc free-list fix, 600 cycles would grow slot_capacity past 620+.
    assert!(gdi.slot_capacity() < 320, "GDI slot table grew unboundedly: slot_capacity = {}", gdi.slot_capacity());
}

#[test]
fn destroy_window_dcs_reclaims_common_persistent_and_parked_dcs() {
    let mut gdi = Gdi::new();
    for cycle in 1u64..=300 {
        let hwnd = 0x1000 + cycle;
        let common = gdi.create_display_dc(hwnd, false);
        assert!(gdi.release_display_dc(u64::from(common))); // parks the DC
        let _leaked_common = gdi.create_display_dc(hwnd, false);
        let _persistent = gdi.create_display_dc(hwnd, true);
        gdi.destroy_window_dcs(hwnd);
    }
    assert_eq!(gdi.live_object_count(), 0);
    assert!(gdi.slot_capacity() < 320, "window DC churn grew slot_capacity unboundedly: {}", gdi.slot_capacity());
}
