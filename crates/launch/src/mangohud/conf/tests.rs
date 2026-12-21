use super::*;

#[test]
fn a_legacy_file_lists_mangohuds_default_rows_unless_turned_off() {
    let c = Conf::parse("gpu_temp\nfps=0\ncpu_temp=1\nram\n");
    assert_eq!(c.shown(), ["gpu_stats", "cpu_stats", "ram", "frame_timing"], "MangoHud's order, not the file's");
    assert!(c.is_on("gpu_temp") && c.is_on("cpu_temp"));
    assert!(c.is_on("frametime"), "on until the file turns it off");
    assert!(!c.ours);
    let text = c.to_text();
    assert!(text.starts_with(&format!("{HEADER}\nlegacy_layout=0\n")));
    assert!(!text.contains("fps"), "a row that is off is not listed:\n{text}");
}

#[test]
fn a_legacy_file_keeps_its_list_rows_and_comments_out_what_it_did_not_draw() {
    let c = Conf::parse("graphs=gpu_load,cpu_load\nfps_metrics=avg,0.01\ncustom_text=Hi\nexec=uname -r\n");
    assert!(c.is_on("graphs") && c.is_on("fps_metrics"));
    assert_eq!(c.value("graphs"), Some("gpu_load,cpu_load"));
    assert!(c.rows().iter().all(|(k, _)| *k != "custom_text" && *k != "exec"), "the legacy layout never drew them");
    assert!(c.to_text().ends_with("\n#custom_text=Hi\n#exec=uname -r\n"), "{}", c.to_text());
    assert_eq!(Conf::parse("fps_only\n").shown(), ["fps_only"], "fps_only leaves the legacy layout by itself");
}

#[test]
fn without_the_legacy_layout_the_files_order_is_the_huds_and_stays() {
    let mut c = Conf::parse("legacy_layout=0\nfps\ncustom_text=Kernel\nexec=uname -r\ngpu_stats\nvram=0\nhdr=0\n");
    assert_eq!(c.shown(), ["fps", "gpu_stats", "hdr"], "hdr shows whatever its value");
    c.set_on("cpu_stats", true);
    c.set_on("time", true);
    let text = c.to_text();
    let body: Vec<&str> = text.lines().skip(2).collect();
    assert_eq!(body, ["time", "fps", "custom_text=Kernel", "exec=uname -r", "gpu_stats", "cpu_stats", "vram=0", "hdr=0"]);
    assert_eq!(
        c.rows().iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        ["time", "fps", "custom_text", "exec", "gpu_stats", "cpu_stats", "hdr"]
    );
}

#[test]
fn comments_and_spaces_go_and_mangohud_reads_numbers() {
    let c = Conf::parse("# a comment\n  font_size = 32  # big\nbackground_alpha=0.3\nfps=true\ntext_outline=0\n");
    assert_eq!(c.value("font_size"), Some("32"));
    assert_eq!(c.value("background_alpha"), Some("0.3"));
    assert!(!c.is_on("fps"), "`true` is not a number: MangoHud reads 0");
    assert!(!c.is_on("text_outline"));
    assert_eq!(c.value_or_default("position"), Some("top-left"));
}

#[test]
fn switches_on_by_default_are_written_off_and_rows_are_left_out() {
    let mut c = Conf::parse("legacy_layout=0\n");
    c.set_on("fps", true);
    c.set_on("frametime", false);
    c.set_on("gpu_temp", true);
    c.set_on("gpu_temp", false);
    assert_eq!(c.get("frametime"), Some(Some("0")));
    assert_eq!(c.get("gpu_temp"), None);
    c.set_on("fps", false);
    assert_eq!(c.get("fps"), None);
    c.set("font_size", " 30 ");
    assert_eq!(c.value("font_size"), Some("30"));
    c.set("font_size", "");
    assert_eq!(c.get("font_size"), None);
}

#[test]
fn repeated_lines_of_rows_drawn_once_per_line_stay() {
    let c = Conf::parse("legacy_layout=0\ncustom_text=Hello\nfps\ngraphs=gpu_load\ncustom_text=World\ngraphs=cpu_load\nfps=1\n");
    let text = c.to_text();
    assert_eq!(text.matches("custom_text=").count(), 2);
    assert_eq!(text.matches("graphs=").count(), 2);
    assert_eq!(text.matches("\nfps").count(), 1, "a switch's last value wins:\n{text}");
    let again = Conf::parse(&text);
    assert!(again.ours);
    assert_eq!(again.to_text(), text, "reading what Heronite wrote changes nothing");
}

#[test]
fn the_overlays_block_is_written_back_as_it_came() {
    let block = "# Heronite: HUD shown or hidden by the in-game overlay (removed when the game ends)\nno_display=1\n";
    let mut c = Conf::parse(&format!("legacy_layout=0\nfps\n{block}"));
    assert!(c.others().all(|(k, _)| k != "no_display"), "the block's line is not a setting of the user's");
    c.set_on("ram", true);
    assert!(c.to_text().ends_with(&format!("\n{block}")), "{}", c.to_text());
}

#[test]
fn a_preset_replaces_the_rows_and_keeps_the_look() {
    let mut c = Conf::parse("legacy_layout=0\nfps\nram\nswap\nfont_size=30\ncustom_text=x\n");
    c.set_rows(&["fps", "gpu_stats"], &["gpu_temp"]);
    assert_eq!(c.shown(), ["gpu_stats", "fps"], "in MangoHud's order");
    assert!(!c.is_on("swap"));
    assert_eq!(c.value("font_size"), Some("30"));
    assert_eq!(c.others().count(), 1);
}

#[test]
fn every_new_file_of_the_users_is_kept_once_and_reset_keeps_the_file_watched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("MangoHud/MangoHud.conf");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "# mine\nfps\n").unwrap();
    let mut c = Conf::load(&path).unwrap();
    c.set_on("ram", true);
    let written = c.save(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
    assert_eq!(backup_paths(&path), [dir.path().join("MangoHud/MangoHud.conf.bak")]);
    let mut c = Conf::load(&path).unwrap();
    assert!(c.ours);
    c.set_on("vram", true);
    c.save(&path).unwrap();
    assert_eq!(backup_paths(&path).len(), 1, "Heronite's own file is not kept");
    // Another program rewrote it: that one is kept too, beside the first.
    std::fs::write(&path, "# another editor\nlegacy_layout=0\nfps\n").unwrap();
    Conf::load(&path).unwrap().save(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("MangoHud/MangoHud.conf.bak.1")).unwrap(),
        "# another editor\nlegacy_layout=0\nfps\n"
    );
    assert_eq!(std::fs::read_to_string(dir.path().join("MangoHud/MangoHud.conf.bak")).unwrap(), "# mine\nfps\n");
    // Back to MangoHud's own: the file stays (MangoHud watches it), holding nothing.
    let text = Conf::reset(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(Conf::load(&path).unwrap().shown(), ["gpu_stats", "cpu_stats", "fps", "frame_timing"], "MangoHud's own rows");
}

#[test]
fn the_blocks_of_other_parts_of_heronite_come_out_of_a_copy() {
    let block = "# Heronite: HUD shown or hidden by the in-game overlay (removed when the game ends)\nno_display=1\n";
    assert_eq!(without_blocks(&format!("fps\n{block}\n# mine\nram\n")), "fps\n\n# mine\nram\n");
    assert_eq!(without_blocks(&format!("fps\n{block}ram\n")), "fps\nram\n", "the user's lines after it stay");
    assert_eq!(without_blocks(&format!("{block}fps_limit=60\n")), "fps_limit=60\n", "the block ends at its no_display");
    let ours = "# Heronite: the game's FPS limit, changed by the in-game overlay\nfps_limit=90\nfps_limit_method=early\nno_display=0\n";
    assert_eq!(without_blocks(&format!("fps\n{ours}")), "fps\n");
    assert_eq!(
        without_blocks(&format!("{HEADER}\nlegacy_layout=0\nfps\n")),
        format!("{HEADER}\nlegacy_layout=0\nfps\n"),
        "Heronite's own file stays"
    );
}

#[test]
fn writing_in_place_keeps_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("MangoHud.conf");
    write_in_place(&path, "fps\nram\nvram\n").unwrap();
    write_in_place(&path, "fps\nram\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fps\nram\n");
    write_in_place(&path, "fps\ncpu_stats\nram\n").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fps\ncpu_stats\nram\n");
}

#[test]
fn colours_and_keys_are_checked_before_they_are_written() {
    assert_eq!(params::colour("2e9762"), Some((0x2e, 0x97, 0x62)));
    assert_eq!(params::colour("#2e9762"), None);
    assert_eq!(params::colour_text((0x2e, 0x97, 0x62)), "2E9762");
    assert!(params::valid_keys("Shift_R+F12"));
    assert!(!params::valid_keys("Shift_R+"));
    assert!(!params::valid_keys("F12 # x"));
}
