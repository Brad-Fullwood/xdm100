use super::*;

#[gpui::test]
fn chapter_link_round_trips_without_opening_anything(cx: &mut TestAppContext) {
    let (app, sent, cx) = open_transcript(cx);
    click(cx, "chapters");
    click(cx, "chapter-list");
    click(cx, "chapter-list-1");
    click(cx, "copy-time-link");
    let key = cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(key, "xdm100:one:48000:480000:595200:1:0:2:1");
    click(cx, "chapter-list");
    click(cx, "chapter-list-0");
    app.read_with(cx, |app, _| assert_eq!(app.reading.selection(), Some([1., 2.9])));
    click(cx, "open-time-link");
    app.read_with(cx, |app, _| assert_eq!(app.reading.selection(), Some([10., 12.4])));
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert!(requests(&sent).is_empty());
}

fn fixture(root: &std::path::Path) -> RecordingEntry {
    let mut entry = recording("rec-42", 42);
    entry.dir = root.join(&entry.id);
    entry.mix_file = entry.dir.join("mix.wav");
    entry.duration_secs = 3600.;
    std::fs::create_dir(&entry.dir).unwrap();
    xdm100_core::recording::save_recording_meta(&entry).unwrap();
    std::fs::write(&entry.mix_file, b"synthetic original").unwrap();
    std::fs::write(entry.dir.join("transcript.json"), b"original words").unwrap();
    entry
}

fn load(app: &Entity<MicApp>, cx: &mut VisualTestContext, entry: &RecordingEntry, text: Transcript) {
    load_with_audio(app, cx, entry, text, Some(3600 * 48_000));
}

fn load_with_audio(app: &Entity<MicApp>, cx: &mut VisualTestContext, entry: &RecordingEntry, text: Transcript, mock: Option<usize>) {
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![entry.clone()])), cx);
        app.reading.library_root = Some(entry.dir.parent().unwrap().to_owned());
        app.reading.mock_frames = mock;
        app.receive(Update::Service(Event::Transcript { dir: entry.dir.clone(), transcript: Some(text) }), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn rename_reopen_and_export_the_last_word_at_its_original_frames(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = fixture(root.path());
    let originals = [entry.mix_file.clone(), entry.dir.join("transcript.json"), entry.dir.join("recording.json")];
    let bytes = || originals.each_ref().map(|p| std::fs::read(p).unwrap());
    let before = bytes();
    let mut text = transcript();
    let start = 3_599.750_017;
    text.said.push(Said { who: None, words: vec![Word { start, end: 3600., text: "Fin.".into() }] });
    text.cuts = vec![[3., 9.], [3599.8, 3599.9]];
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load(&app, cx, &entry, text.clone());
    click(cx, "chapters");
    requests(&sent);
    click(cx, "chapter-list");
    click(cx, "chapter-list-2");
    for name in ["Ending", "Finale"] {
        click(cx, "bookmark-label");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(name);
        click(cx, "save-bookmark");
        app.read_with(cx, |app, _| assert_eq!(app.clip_label().as_deref(), Some(name)));
    }
    click(cx, "copy-time-link");
    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "xdm100:rec-42:48000:172788000:172800000:3:0:3:0");
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert_eq!(bytes(), before);
    assert!(requests(&sent).is_empty());

    app.update(cx, |app, cx| app.select_recording(None, cx));
    load(&app, cx, &entry, text);
    click(cx, "chapters");
    requests(&sent);
    click(cx, "bookmarks");
    click(cx, "bookmarks-0");
    app.read_with(cx, |app, _| {
        assert_eq!(app.bookmark_text(), "Finale");
        assert_eq!(app.clip_preview().unwrap(), "Finale · Original 59:59–1:00:00 · frames 172788000..172800000 at 48000 Hz · Cut 172790400..172795200 · Edited copy 6720 frames (4800 cut, 480 overlapped)");
    });
    for (width, height) in [(720., 900.), (1280., 760.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        for id in
            ["chapter-list", "bookmarks", "bookmark-label", "save-bookmark", "copy-time-link", "open-time-link", "play-from", "save-clip"]
        {
            let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("missing {id}"));
            assert!(bounds.left() >= px(0.) && bounds.right() <= px(width), "{id} {bounds:?}");
            assert!(bounds.top() >= px(0.) && bounds.bottom() <= px(height), "{id} {bounds:?}");
        }
    }
    click(cx, "play-from");
    assert_eq!(requests(&sent), [Request::PlayClip { file: entry.mix_file.clone(), span: [start, 3600.] }]);
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| Some("/copies/Finale.wav".into()));
    cx.run_until_parked();
    let [Request::SaveCopy { cuts, output, .. }] = &requests(&sent)[..] else { panic!("expected one edited copy") };
    assert_eq!(output, &PathBuf::from("/copies/Finale.wav"));
    assert_eq!(cuts, &[[0., start], [3599.8, 3599.9], [3600., f64::from(u32::MAX)]]);
    assert_eq!(bytes(), before);
}

#[gpui::test]
fn stale_bookmarks_and_foreign_files_are_never_replaced(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = fixture(root.path());
    let path = entry.dir.join("bookmarks.json");
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load(&app, cx, &entry, transcript());
    click(cx, "chapters");
    requests(&sent);
    click(cx, "chapter-list");
    click(cx, "chapter-list-0");
    click(cx, "bookmark-label");
    cx.simulate_input("Change");
    let other = br#"{"bookmarks_v1":{"other":"Other window"}}"#;
    std::fs::write(&path, other).unwrap();
    click(cx, "save-bookmark");
    assert!(!on_screen(cx, "save-bookmark"));
    assert_eq!(std::fs::read(&path).unwrap(), other);
    for bad in ["{}", "not a bookmark file"] {
        std::fs::write(&path, bad).unwrap();
        click(cx, "chapters");
        click(cx, "chapters");
        assert!(!on_screen(cx, "save-bookmark"));
        assert_eq!(std::fs::read(&path).unwrap(), bad.as_bytes());
    }
    assert!(requests(&sent).is_empty());
}

#[gpui::test]
fn bookmark_a_search_hit_and_reject_a_rename_during_export(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = fixture(root.path());
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load(&app, cx, &entry, transcript());
    click(cx, "chapters");
    requests(&sent);
    click(cx, "search-words");
    cx.simulate_input("first point");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    click(cx, "bookmark-label");
    cx.simulate_input("Seeds");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    click(cx, "chapter-list");
    click(cx, "chapter-list-1");
    click(cx, "bookmarks");
    click(cx, "bookmarks-0");
    app.read_with(cx, |app, _| {
        assert_eq!(app.reading.selection(), Some([1.5, 2.4]));
        assert_eq!(app.clip_label().as_deref(), Some("Seeds"));
    });
    click(cx, "save-clip");
    app.update(cx, |app, cx| app.save_bookmark("Seedlings".into(), cx));
    cx.run_until_parked();
    cx.simulate_new_path_selection(|_| Some("/copies/Seeds.wav".into()));
    cx.run_until_parked();
    assert!(requests(&sent).is_empty());
    app.read_with(cx, |app, _| assert_eq!(app.clip_label().as_deref(), Some("Seedlings")));
}

fn two_seconds(root: &std::path::Path) -> RecordingEntry {
    let mut entry = fixture(root);
    entry.duration_secs = 0.5;
    entry.sample_rate = 44_100;
    xdm100_core::recording::save_recording_meta(&entry).unwrap();
    let spec = hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut wav = hound::WavWriter::create(&entry.mix_file, spec).unwrap();
    for _ in 0..192_000 {
        wav.write_sample(0i16).unwrap();
    }
    wav.finalize().unwrap();
    entry
}

fn ending(start: f64) -> Transcript {
    let words = vec![Word { start, end: 2.2, text: "Pear".into() }];
    Transcript { said: vec![Said { who: None, words }], cuts: vec![] }
}

#[gpui::test]
fn wav_bounds_override_stale_rate_and_duration(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let before = std::fs::read(&entry.mix_file).unwrap();
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    requests(&sent);
    click(cx, "chapters");
    click(cx, "chapter-list");
    click(cx, "chapter-list-0");
    app.read_with(cx, |app, _| {
        let preview = app.clip_preview().unwrap();
        assert!(preview.contains("frames 91200..96000 at 48000 Hz · Edited copy 4800 frames"), "{preview}");
    });
    click(cx, "copy-time-link");
    assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "xdm100:rec-42:48000:91200:96000:0:0:0:0");
    click(cx, "play-from");
    assert_eq!(requests(&sent), [Request::PlayClip { file: entry.mix_file.clone(), span: [1.9, 2.] }]);
    click(cx, "save-clip");
    cx.simulate_new_path_selection(|_| Some("/copies/Ending.wav".into()));
    cx.run_until_parked();
    let [Request::SaveCopy { cuts, .. }] = &requests(&sent)[..] else { panic!("expected one copy") };
    assert_eq!(xdm100_core::transcript::edited_len(96_000, 48_000, cuts), 4800);
    assert_eq!(std::fs::read(&entry.mix_file).unwrap(), before);
}

#[gpui::test]
fn wav_bounds_hide_words_beyond_eof(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(2.1), None);
    requests(&sent);
    app.update(cx, |app, cx| {
        app.reading.go_to([2.1, 2.2]);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!on_screen(cx, "save-clip") && !on_screen(cx, "play-from"));
    click(cx, "chapters");
    assert!(!on_screen(cx, "chapter-list") && !on_screen(cx, "copy-time-link"));
    app.read_with(cx, |app, _| assert!(app.clip_preview().is_none()));
    assert!(requests(&sent).is_empty());
}

#[gpui::test]
fn reopened_search_proposes_saved_name_with_chapters_closed(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    click(cx, "chapters");
    click(cx, "chapter-list");
    click(cx, "chapter-list-0");
    click(cx, "bookmark-label");
    cx.simulate_input("Pear tree");
    click(cx, "save-bookmark");
    app.read_with(cx, |app, _| assert_eq!(app.clip_label().as_deref(), Some("Pear tree")));
    app.update(cx, |app, cx| app.select_recording(None, cx));
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    requests(&sent);
    click(cx, "search-words");
    cx.simulate_input("Pear");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert!(!on_screen(cx, "chapter-list"));
    click(cx, "save-clip");
    assert!(cx.did_prompt_for_new_path());
    app.read_with(cx, |app, _| {
        assert_eq!(app.copies.suggested, Some(format!("Pear tree.{}", app.export_format.extension())));
    });
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert!(requests(&sent).is_empty());
}

#[gpui::test]
fn wav_bounds_clamp_the_last_word_and_partial_cuts(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut entry = two_seconds(root.path());
    entry.sample_rate = 48_000;
    entry.duration_secs = 15.;
    xdm100_core::recording::save_recording_meta(&entry).unwrap();
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    app.update(cx, |app, _| {
        app.reading.go_to([1.9, 2.2]);
        let preview = app.clip_preview().unwrap();
        assert!(preview.contains("Edited copy 4800 frames"), "{preview}");
        app.reading.transcript.as_mut().unwrap().cuts = vec![[1.92, 1.95], [1.99, 2.1]];
        let preview = app.clip_preview().unwrap();
        assert!(preview.contains("Edited copy 2400 frames (1920 cut, 480 overlapped)"), "{preview}");
        app.reading.transcript.as_mut().unwrap().cuts = vec![[1.9, 2.]];
        assert!(app.clip_cuts([1.9, 2.2]).is_none());
    });
}

#[gpui::test]
fn wav_bounds_reject_a_truncated_mix_and_a_late_header(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let (app, _, cx) = open(cx, OLD, Page::Recordings);
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![entry.clone()])), cx);
        app.reading.library_root = Some(root.path().to_owned());
        app.receive(Update::Service(Event::Transcript { dir: entry.dir.clone(), transcript: Some(ending(1.9)) }), cx);
        // A refreshed listing changed identity while the first read was in flight.
        app.recordings[0].id = "rec-replaced".into();
        app.reading.go_to([1.9, 2.2]);
    });
    cx.run_until_parked();
    app.read_with(cx, |app, _| assert!(app.clip_preview().is_none()));
    app.update(cx, |app, cx| app.select_recording(None, cx));
    std::fs::OpenOptions::new().write(true).open(&entry.mix_file).unwrap().set_len(80).unwrap();
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    app.update(cx, |app, cx| {
        app.reading.go_to([1.9, 2.2]);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!on_screen(cx, "save-clip") && !on_screen(cx, "play-from"));
    app.read_with(cx, |app, _| assert!(app.clip_preview().is_none()));
}

#[gpui::test]
fn reopening_chapters_refreshes_another_windows_rename_and_keeps_the_draft(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    requests(&sent);
    click(cx, "chapters");
    click(cx, "chapter-list");
    click(cx, "chapter-list-0");
    click(cx, "bookmark-label");
    cx.simulate_input("Pear tree");
    click(cx, "save-bookmark");
    click(cx, "bookmark-label");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Local draft");
    click(cx, "chapters");

    // A second Library window renames this exact selection while the panel is closed.
    let path = entry.dir.join("bookmarks.json");
    let other = std::fs::read_to_string(&path).unwrap().replace("Pear tree", "Orchard");
    std::fs::write(&path, &other).unwrap();
    click(cx, "chapters");
    app.read_with(cx, |app, _| {
        assert_eq!(app.clip_label().as_deref(), Some("Orchard"));
        assert_eq!(app.bookmark_text(), "Local draft");
        assert!(app.clip_preview().unwrap().starts_with("Orchard · "));
    });
    click(cx, "save-clip");
    app.read_with(cx, |app, _| assert_eq!(app.copies.suggested, Some(format!("Orchard.{}", app.export_format.extension()))));
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), other);
    assert!(requests(&sent).is_empty());
}

#[gpui::test]
fn reopening_chapters_blocks_clip_pickers_during_refresh_and_rejects_the_old_target(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = two_seconds(root.path());
    let path = entry.dir.join("bookmarks.json");
    let names = r#"{"bookmarks_v1":{"xdm100:rec-42:48000:91200:96000:0:0:0:0":"Pear tree"}}"#;
    std::fs::write(&path, names).unwrap();
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load_with_audio(&app, cx, &entry, ending(1.9), None);
    requests(&sent);
    app.update(cx, |app, cx| {
        app.reading.go_to([1.9, 2.2]);
        assert_eq!(app.clip_label().as_deref(), Some("Pear tree"));
        app.toggle_chapters(cx);
        // The background result cannot be applied until this update returns.
        assert!(!app.clip_names_ready());
        app.export_audio(app.clip_span(), cx);
        assert!(app.copies.suggested.is_none());
    });
    cx.run_until_parked();
    assert!(!cx.did_prompt_for_new_path());
    click(cx, "save-clip");
    assert!(cx.did_prompt_for_new_path());
    std::fs::write(&path, names.replace("Pear tree", "Orchard")).unwrap();
    app.update(cx, |app, cx| {
        // Close and reopen twice before the first refresh can complete.
        for _ in 0..2 {
            app.toggle_chapters(cx);
            app.toggle_chapters(cx);
        }
        assert!(!app.clip_names_ready());
        assert_ne!(app.clip_label().as_deref(), Some("Pear tree"));
    });
    cx.simulate_new_path_selection(|_| Some("/copies/Pear tree.mp3".into()));
    cx.run_until_parked();
    assert!(requests(&sent).is_empty());
    app.read_with(cx, |app, _| {
        assert!(app.clip_names_ready());
        assert_eq!(app.bookmark_text(), "Orchard");
    });
}
