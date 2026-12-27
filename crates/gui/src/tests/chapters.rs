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
    app.update(cx, |app, cx| {
        app.receive(Update::Service(Event::Recordings(vec![entry.clone()])), cx);
        app.receive(Update::Service(Event::Transcript { dir: entry.dir.clone(), transcript: Some(text) }), cx);
        app.reading.chapters.root = Some(entry.dir.parent().unwrap().to_owned());
    });
    cx.run_until_parked();
    click(cx, "chapters");
}

#[gpui::test]
fn rename_reopen_and_export_the_last_word_at_its_original_frames(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let entry = fixture(root.path());
    let originals = [entry.mix_file.clone(), entry.dir.join("transcript.json"), entry.dir.join("recording.json")];
    let bytes = || originals.each_ref().map(|p| std::fs::read(p).unwrap());
    let before = bytes();
    let mut text = transcript();
    let start = 3599.750_017;
    text.said.push(Said { who: None, words: vec![Word { start, end: 3600., text: "Fin.".into() }] });
    text.cuts = vec![[3., 9.], [3599.8, 3599.9]];
    let (app, sent, cx) = open(cx, OLD, Page::Recordings);
    load(&app, cx, &entry, text.clone());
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
