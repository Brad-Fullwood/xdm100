//! What the Voice page knows: the recording it looks at, the sound that is tried on it, and the
//! landscape as it moves.
use crate::{
    app::{MicApp, Page},
    controls::Control,
    hero::Shared,
    landscape::{self, COLOURS, Camera, Eye, Heights, Scene, pitch_line, wave},
    light::{picture, smooth},
};
use gpui::{Bounds, Context, Corners, Pixels, Point, RenderImage, Window, px};
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use xdm100_core::{
    ipc::Request,
    settings::Preset,
    studio::{SPECTRUM, Studio, StudioMeters},
    study::{ROWS, Study, StudyRequest, Taste, Through},
    words::Who,
};

/// Where the sound being tried comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// What everyone hears now.
    Mine,
    /// Worked out for the voice in the recording.
    Fitted,
    Preset(String),
    /// A dial was turned.
    Own,
}

/// Live land is this long, in rows of 50 ms.
const LIVE: usize = 240;
/// One land takes this long to take the place of the other.
const WAVE: f32 = 1.1;
const GROW: f32 = 1.2;

pub struct Lab {
    pub live: bool,
    /// What was measured shows in the place of the dials, where a window has no room for both.
    pub about: bool,
    /// Live only until there is a recording.
    waits: bool,
    /// The recording that was asked for.
    pub dir: Option<PathBuf>,
    /// The side we are waiting for, or none while discovering what the recording contains.
    pub speaker: Option<Who>,
    pub study: Option<Box<Study>>,
    /// The Library asked for it, and plays the recording as it is.
    library: bool,
    /// The service is working on an answer.
    pub waiting: bool,
    /// The sound has changed since then.
    again: bool,
    pub studio: Studio,
    pub origin: Origin,
    pub playing: bool,
    started: Instant,
    pub processed: bool,
    pub through: Through,
    pub land: Shared<Land>,
    /// Where a press began, and the eye at that time.
    press: Option<(Point<Pixels>, Eye)>,
    turned: bool,
    pub hover: Option<[f32; 2]>,
}

impl Lab {
    pub fn new() -> Self {
        Self {
            live: false,
            about: false,
            waits: false,
            dir: None,
            speaker: None,
            study: None,
            library: false,
            waiting: false,
            again: false,
            studio: Studio::default(),
            origin: Origin::Mine,
            playing: false,
            started: Instant::now(),
            processed: false,
            through: Through::Plain,
            land: Rc::new(RefCell::new(Land::new())),
            press: None,
            turned: false,
            hover: None,
        }
    }

    /// The seconds of the recording that are on screen.
    pub fn part(&self) -> Option<[f64; 2]> {
        let study = self.study.as_ref().filter(|s| s.error.is_none() && !self.live)?;
        Some([study.from, study.from + study.secs])
    }

    /// The Library shows the landscape of its recording too, where the window has room for it.
    pub fn shows_on_library(&self) -> bool {
        self.library && self.part().is_some()
    }

    fn taste(&self) -> Taste {
        Taste { processed: self.processed, studio: self.studio.clone(), through: self.through }
    }
}

/// Draws landscapes on a thread of its own, one at a time. On a busy computer a picture can take
/// ten times as long as usual, and the window must not wait for it.
#[derive(Default)]
struct Artist {
    /// The thread ends when this is dropped.
    line: Option<(mpsc::Sender<Order>, mpsc::Receiver<Order>)>,
    busy: bool,
}

/// What to draw, and then the picture of it.
struct Order {
    size: [u32; 2],
    eye: Eye,
    heights: [Heights; 2],
    second: Vec<f32>,
    pitch: Vec<f32>,
    head: Option<f32>,
    ground: [f32; 3],
    shift: f32,
    grown: f32,
    drawn: Vec<u8>,
}

impl Order {
    fn draw(&mut self) {
        let scene = Scene {
            heights: &self.heights,
            second: &self.second,
            pitch: &self.pitch,
            head: self.head,
            colours: COLOURS,
            ground: self.ground,
            shift: self.shift,
            grown: self.grown,
        };
        self.drawn = landscape::draw(self.size[0] as usize, self.size[1] as usize, self.eye, &scene);
    }
}

impl Artist {
    fn start(&mut self, order: Order) {
        let (orders, _) = self.line.get_or_insert_with(|| {
            let (orders, waiting) = mpsc::channel::<Order>();
            let (ready, done) = mpsc::channel();
            std::thread::spawn(move || {
                for mut order in waiting {
                    order.draw();
                    if ready.send(order).is_err() {
                        return;
                    }
                }
            });
            (orders, done)
        });
        self.busy = orders.send(order).is_ok();
    }

    fn finished(&mut self) -> Option<Order> {
        let done = self.line.as_ref()?.1.try_recv().ok()?;
        self.busy = false;
        Some(done)
    }
}

/// The landscape on screen, and how it is changing.
pub struct Land {
    heights: [Heights; 2],
    /// Where the second one is going.
    to: Heights,
    pitch: Vec<f32>,
    /// The notes at the edges of the band of the pitch, in Hz.
    pub pitches: [f32; 2],
    /// How much of the second one showed when the last change began.
    from: Vec<f32>,
    second: Vec<f32>,
    /// What it changes to, from which row, and since when.
    change: Option<(f32, f32, Instant)>,
    grown: Option<Instant>,
    /// What is heard now, in seconds, and when that was.
    heard: Option<(f32, Instant)>,
    secs: f32,
    eye: Eye,
    eye_to: Eye,
    sway: f32,
    /// The loudest level of late, and the last row, of a live land.
    loudest: f32,
    pushed: Option<Instant>,
    drawn: Instant,
    shown: Option<(Arc<RenderImage>, [u32; 2])>,
    artist: Artist,
    stale: bool,
    pub camera: Option<Camera>,
    pub area: Bounds<Pixels>,
}

impl Land {
    fn new() -> Self {
        Self {
            heights: [Heights::flat(2), Heights::flat(2)],
            to: Heights::flat(2),
            pitch: vec![],
            pitches: [0.0; 2],
            from: vec![0.0; 2],
            second: vec![0.0; 2],
            change: None,
            grown: None,
            heard: None,
            secs: 1.0,
            eye: Eye::default(),
            eye_to: Eye::default(),
            sway: 0.0,
            loudest: -30.0,
            pushed: None,
            drawn: Instant::now(),
            shown: None,
            artist: Artist::default(),
            stale: true,
            camera: None,
            area: Bounds::default(),
        }
    }

    /// The voice as it is now, with studio sound.
    pub fn live() -> Self {
        let mut land = Self::new();
        land.go_live(true);
        (land.eye, land.eye_to) = (Eye::STRIP, Eye::STRIP);
        land
    }

    /// A new recording, or the same one with another sound.
    fn show(&mut self, study: &Study, new: bool, processed: bool) {
        let after = Heights::of(&study.after);
        if new {
            let rows = after.rows().max(2);
            let [low, _, high] = study.portrait.pitch.unwrap_or([80.0, 120.0, 180.0]);
            self.heights = [Heights::of(&study.before), after.clone()];
            self.pitch = pitch_line(&study.pitch, low, high);
            self.pitches = landscape::band(low, high);
            self.second = vec![if processed { 1.0 } else { 0.0 }; rows];
            self.from = self.second.clone();
            (self.change, self.heard, self.pushed) = (None, None, None);
            self.secs = study.secs as f32;
            self.grown = Some(Instant::now());
        }
        self.to = after;
        self.stale = true;
    }

    fn go_live(&mut self, processed: bool) {
        self.heights = [Heights::flat(LIVE), Heights::flat(LIVE)];
        self.to = Heights::flat(LIVE);
        self.pitch.clear();
        self.second = vec![if processed { 1.0 } else { 0.0 }; LIVE];
        self.from = self.second.clone();
        (self.change, self.grown, self.heard) = (None, None, None);
        self.pushed = Some(Instant::now());
        self.stale = true;
    }

    pub fn hear(&mut self, meters: &StudioMeters) {
        if self.pushed.is_none() || meters.before.len() != SPECTRUM {
            return;
        }
        let top = meters.before.iter().copied().fold(-100.0, f32::max);
        self.loudest = (self.loudest - 0.02).max(top).clamp(-52.0, 0.0);
        let louder = -20.0 - self.loudest;
        self.heights[0].push(&meters.before, louder);
        self.heights[1].push(&meters.after, louder);
        self.to = self.heights[1].clone();
        self.pushed = Some(Instant::now());
        self.stale = true;
    }

    /// Show the other sound, from where the voice is now outwards.
    fn switch(&mut self, processed: bool) {
        let rows = self.second.len() as f32;
        let from = if self.pushed.is_some() { rows } else { self.head().unwrap_or(rows / 2.0) };
        self.from = self.second.clone();
        self.change = Some((if processed { 1.0 } else { 0.0 }, from, Instant::now()));
    }

    /// The seconds that are heard now.
    pub fn now(&self) -> Option<f32> {
        // Readings come 20 times a second.
        self.heard.map(|(at, when)| (at + when.elapsed().as_secs_f32().min(0.2)).min(self.secs))
    }

    fn head(&self) -> Option<f32> {
        self.now().map(|at| at * ROWS as f32)
    }

    fn follow(&mut self, at: Option<f32>) {
        self.heard = at.map(|at| {
            // Small differences are the readings being early or late.
            let guess = self.now().filter(|now| (now - at).abs() < 0.15);
            (guess.map_or(at, |now| now + (at - now) * 0.15), Instant::now())
        });
        self.stale = true;
    }

    pub fn paint(&mut self, area: Bounds<Pixels>, clock: f32, ground: [f32; 3], window: &mut Window) {
        let (w, h) = (f32::from(area.size.width) as usize, f32::from(area.size.height) as usize);
        if w < 40 || h < 40 {
            return;
        }
        let since = std::mem::replace(&mut self.drawn, Instant::now()).elapsed().as_secs_f32().min(0.1);
        let part = 1.0 - (-since / 0.10).exp();

        // The second land follows its dials.
        if self.to.0.len() == self.heights[1].0.len() && self.pushed.is_none() {
            let mut most = 0.0f32;
            for (now, to) in self.heights[1].0.iter_mut().zip(&self.to.0) {
                let step = (to - *now) * part;
                most = most.max(step.abs());
                *now += step;
            }
            self.stale |= most > 0.001;
        }
        if let Some((to, row, when)) = self.change {
            let part = when.elapsed().as_secs_f32() / WAVE;
            let reached = wave(self.second.len(), row, part.min(1.0));
            for ((now, from), reached) in self.second.iter_mut().zip(&self.from).zip(reached) {
                *now = from + (to - from) * reached;
            }
            if part >= 1.0 {
                self.change = None;
            }
            self.stale = true;
        }
        let grown = self.grown.map_or(1.0, |when| when.elapsed().as_secs_f32() / GROW);
        if grown < 1.0 {
            self.stale = true;
        } else {
            self.grown = None;
        }
        // The eye drifts a little while the voice is heard.
        let sways = if self.heard.is_some() || self.pushed.is_some() { 1.0 } else { 0.0 };
        self.sway += (sways - self.sway) * (1.0 - (-since / 1.5).exp());
        let (dx, dy) = (self.eye_to.turn - self.eye.turn, self.eye_to.rise - self.eye.rise);
        self.eye.turn += dx * part;
        self.eye.rise += dy * part;
        self.stale |= dx.abs() + dy.abs() > 0.001 || self.sway > 0.01;

        let size = [w as u32, h as u32];
        let eye = Eye {
            turn: self.eye.turn + self.sway * 0.055 * (clock * 0.33).sin(),
            rise: self.eye.rise + self.sway * 0.05 * (clock * 0.21).cos(),
            ..self.eye
        };
        if let Some(done) = self.artist.finished() {
            self.show_picture(done, window);
        }
        self.camera = Some(Camera::new(w as f32, h as f32, eye));
        let right_size = self.shown.as_ref().is_some_and(|(_, was)| *was == size);
        if !self.artist.busy && (self.stale || !right_size) {
            let live = self.pushed.is_some().then_some(self.second.len() as f32 - 6.0);
            let mut order = Order {
                size,
                eye,
                heights: self.heights.clone(),
                second: self.second.clone(),
                pitch: self.pitch.clone(),
                head: live.or(self.head()),
                ground,
                shift: self.pushed.map_or(0.0, |when| (when.elapsed().as_secs_f32() / 0.05).min(1.5)),
                // Fast at first, and gently to a stop.
                grown: 1.0 - 0.85 * (1.0 - grown.min(1.0)).powi(4),
                drawn: vec![],
            };
            self.stale = false;
            // The first one is waited for, so that the page never opens with a hole.
            if self.shown.is_none() {
                order.draw();
                self.show_picture(order, window);
            } else {
                self.artist.start(order);
            }
        }
        // Readings bring the next frame of a live land. Nothing else does for one that stands still.
        if self.artist.busy && (self.pushed.is_none() || !right_size) {
            window.request_animation_frame();
        }
        self.area = area;
        if let Some((image, _)) = &self.shown {
            let _ = window.paint_image(area, area, Corners::all(px(10.)), image.clone(), 0, false);
        }
    }

    fn show_picture(&mut self, done: Order, window: &mut Window) {
        let new = picture(landscape::across(done.size[0] as usize) as u32, done.size[1], done.drawn);
        if let Some((old, _)) = self.shown.replace((new, done.size)) {
            let _ = window.drop_image(old);
        }
    }

    /// The part of the time and the note under the mouse.
    pub fn under(&self, at: Point<Pixels>) -> Option<[f32; 2]> {
        let (x, y) = (f32::from(at.x - self.area.left()), f32::from(at.y - self.area.top()));
        self.camera?.under(x, y)
    }

    /// The part of the time that was clicked, on the land or in the air over it.
    fn time_at(&self, at: Point<Pixels>) -> Option<f32> {
        let (x, y) = (f32::from(at.x - self.area.left()), f32::from(at.y - self.area.top()));
        self.under(at).map(|[time, _]| time).or_else(|| self.camera?.over(x, y))
    }

    /// Where a place of the land is in the picture, on its surface.
    pub fn surface(&self, place: [f32; 2]) -> Option<[f32; 2]> {
        let part = self.second.get((place[0] * (self.second.len() - 1) as f32) as usize)?;
        let [a, b] = self.heights.each_ref().map(|h| h.at(place));
        Some(self.camera?.point(place[0], place[1], a + (b - a) * part))
    }

    /// How strongly a moment is lit: 1 while it is heard.
    pub fn lit(&self, from: f32, to: f32) -> f32 {
        let Some(now) = self.now() else { return 0.0 };
        smooth(from - 0.06, from, now) * (1.0 - smooth(to + 0.05, to + 0.35, now))
    }
}

impl MicApp {
    /// The Voice page opens, or another recording was chosen while it is open.
    pub(crate) fn look_at_voice(&mut self) {
        if self.page != Page::Voice {
            self.lab.library = false;
            return;
        }
        if std::mem::take(&mut self.lab.library) {
            self.lab.land.borrow_mut().follow(None);
        }
        if self.lab.origin == Origin::Mine {
            self.lab.studio = self.studio.clone();
        }
        // Without a recording, the voice as it is now is worth more than an empty page.
        let nothing = self.selected_recording.is_none() && self.state.mic.is_some();
        if nothing != self.lab.waits {
            self.lab.waits = nothing;
            self.lab.live = nothing;
            self.watch_sound();
        }
        if self.lab.live {
            return self.lab.land.borrow_mut().go_live(self.lab.processed);
        }
        let dir = self.selected_recording.clone();
        if dir != self.lab.dir {
            if self.lab.playing {
                self.lab.playing = false;
                self.send(Request::Taste(None));
            }
            self.lab.study = None;
            self.lab.speaker = None;
            self.lab.dir = dir;
            // Not the sound worked out for somebody else.
            if self.lab.origin == Origin::Fitted {
                self.lab.origin = Origin::Mine;
                self.lab.studio = self.studio.clone();
            }
            self.study(None);
        } else if self.lab.study.is_none() {
            self.study(None);
        }
    }

    /// Whether the landscape is not yet that of the recording that is open in the Library.
    pub(crate) fn misses_landscape(&self) -> bool {
        self.page == Page::Recordings && self.selected_recording.is_some() && (!self.lab.library || self.lab.dir != self.selected_recording)
    }

    /// The Library has room for the landscape of its recording. It shows the voice as it was recorded, which is what
    /// plays there.
    pub(crate) fn look_from_library(&mut self, cx: &mut Context<Self>) {
        if !self.misses_landscape() {
            return;
        }
        (self.lab.live, self.lab.waits, self.lab.library) = (false, false, true);
        self.lab.hover = None;
        let new = self.lab.dir != self.selected_recording;
        if new {
            (self.lab.dir, self.lab.study, self.lab.speaker) = (self.selected_recording.clone(), None, None);
            if self.lab.origin == Origin::Fitted {
                (self.lab.origin, self.lab.studio) = (Origin::Mine, self.studio.clone());
            }
        }
        self.lab.processed = false;
        match &self.lab.study {
            Some(study) => self.lab.land.borrow_mut().show(study, true, false),
            None => self.study(None),
        }
        cx.notify();
    }

    /// The recording plays at this second of it. The landscape goes on to the next part by itself.
    pub(crate) fn follow_land(&mut self, at: f64) {
        let Some([from, to]) = self.lab.part() else { return };
        if (from..to).contains(&at) {
            self.lab.land.borrow_mut().follow(Some((at - from) as f32));
        } else if !self.lab.waiting {
            self.lab.land.borrow_mut().follow(None);
            self.study(Some(at));
        }
    }

    pub(crate) fn leave_land(&mut self) {
        if self.lab.library {
            self.lab.land.borrow_mut().follow(None);
        }
    }

    /// Ask for the part that starts here, or for the best one.
    fn study(&mut self, from: Option<f64>) {
        let Some(dir) = self.lab.dir.clone() else { return };
        (self.lab.waiting, self.lab.again) = (true, false);
        self.send(Request::Study(StudyRequest { dir, speaker: self.lab.speaker, from, studio: self.lab.studio.clone() }));
    }

    pub(crate) fn study_speaker(&mut self, speaker: Who, cx: &mut Context<Self>) {
        if self.lab.speaker == Some(speaker) || self.lab.live {
            return;
        }
        if self.lab.playing {
            self.play_taste(false, cx);
        }
        self.lab.study = None;
        self.lab.hover = None;
        self.lab.speaker = Some(speaker);
        if self.lab.origin == Origin::Fitted {
            self.lab.origin = Origin::Mine;
            self.lab.studio = self.studio.clone();
        }
        // Find speech on this side. The other person's busiest stretch may be silence here.
        self.study(None);
        cx.notify();
    }

    pub(crate) fn receive_study(&mut self, study: Study) {
        if Some(&study.dir) != self.lab.dir.as_ref()
            || (self.lab.speaker.is_some() && self.lab.speaker != study.speaker)
        {
            return;
        }
        self.lab.speaker = study.speaker;
        self.lab.waiting = false;
        let place = |s: &Study| (s.dir.clone(), s.from, s.rows());
        let new = self.lab.study.as_ref().map(|s| place(s)) != Some(place(&study));
        if !self.lab.live && study.error.is_none() {
            self.lab.land.borrow_mut().show(&study, new, self.lab.processed);
        }
        let from = study.from;
        self.lab.study = Some(Box::new(study));
        if self.lab.again {
            self.study(Some(from));
        }
    }

    pub(crate) fn show_part(&mut self, from: f64, cx: &mut Context<Self>) {
        self.study(Some(from));
        cx.notify();
    }

    pub(crate) fn hear_taste(&mut self, at: Option<f32>) {
        if !self.lab.playing {
            return;
        }
        // It takes a moment to start. After that, silence means that something else stopped it.
        if at.is_none() && self.lab.started.elapsed() > Duration::from_secs(2) {
            self.lab.playing = false;
        }
        self.lab.land.borrow_mut().follow(at);
    }

    pub(crate) fn play_taste(&mut self, on: bool, cx: &mut Context<Self>) {
        self.lab.playing = on;
        self.lab.started = Instant::now();
        if !on {
            self.lab.land.borrow_mut().follow(None);
        }
        self.send(Request::Taste(on.then(|| self.lab.taste())));
        cx.notify();
    }

    pub(crate) fn hear_through(&mut self, through: Through, cx: &mut Context<Self>) {
        self.lab.through = through;
        self.taste_again(cx);
    }

    fn taste_again(&mut self, cx: &mut Context<Self>) {
        if self.lab.playing {
            self.send(Request::Taste(Some(self.lab.taste())));
        }
        cx.notify();
    }

    /// As recorded, or with the sound being tried.
    pub(crate) fn show_processed(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.lab.processed != on {
            self.lab.processed = on;
            self.lab.land.borrow_mut().switch(on);
        }
        self.taste_again(cx);
    }

    pub(crate) fn go_live(&mut self, live: bool, cx: &mut Context<Self>) {
        if live && self.lab.playing {
            self.play_taste(false, cx);
        }
        (self.lab.live, self.lab.waits) = (live, false);
        self.lab.hover = None;
        if live {
            self.lab.land.borrow_mut().go_live(self.lab.processed);
        } else if let Some(study) = &self.lab.study {
            self.lab.land.borrow_mut().show(study, true, self.lab.processed);
        }
        self.look_at_voice();
        self.watch_sound();
        cx.notify();
    }

    /// Try a sound. It is for the page only, until it is taken into use.
    pub(crate) fn try_sound(&mut self, studio: Studio, origin: Origin, cx: &mut Context<Self>) {
        self.lab.studio = studio;
        self.lab.origin = origin;
        // There is nothing to hear of it as recorded.
        if !self.lab.processed {
            self.show_processed(true, cx);
        } else {
            self.taste_again(cx);
        }
        // One question at a time. The last turn of a dial is asked for when the answer is there.
        if self.lab.waiting {
            self.lab.again = true;
        } else {
            self.study(self.lab.study.as_ref().map(|s| s.from));
        }
    }

    pub(crate) fn turn_try(&mut self, control: Control, value: f64, cx: &mut Context<Self>) {
        let mut studio = self.lab.studio.clone();
        if !studio.on {
            studio.on = true;
            studio.clean.on = false;
            studio.deess.on = false;
            studio.steady.on = false;
            studio.eq.on = false;
        }
        match control {
            Control::Try(module) => {
                let amount = module.of(&mut studio);
                (amount.on, amount.amount) = (value > 0.5, value);
            }
            Control::TryBand(i) => {
                if !studio.eq.on {
                    studio.eq.bands.iter_mut().for_each(|b| b.gain = 0.0);
                    studio.eq.on = true;
                }
                studio.eq.bands[i].gain = value;
                studio.eq.bands[i].on = true;
            }
            _ => return,
        }
        self.try_sound(studio, Origin::Own, cx);
    }

    /// Everyone hears it from now on.
    pub(crate) fn use_try(&mut self, cx: &mut Context<Self>) {
        let studio = self.lab.studio.clone();
        self.edit_studio(cx, |s| *s = studio);
        self.lab.origin = Origin::Mine;
    }

    pub(crate) fn press_land(&mut self, at: Point<Pixels>) {
        self.lab.press = Some((at, self.lab.land.borrow().eye_to));
        self.lab.turned = false;
    }

    pub(crate) fn move_over_land(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        let mut land = self.lab.land.borrow_mut();
        match self.lab.press.filter(|_| pressed) {
            Some((from, eye)) => {
                let (dx, dy) = (f32::from(at.x - from.x), f32::from(at.y - from.y));
                self.lab.turned |= dx.abs() + dy.abs() > 5.0;
                if self.lab.turned {
                    land.eye_to = Eye {
                        turn: (eye.turn - dx * 0.0016).clamp(-0.42, 0.42),
                        rise: (eye.rise + dy * 0.008).clamp(-0.9, 1.9),
                        stretch: 1.0,
                    };
                    self.lab.hover = None;
                }
            }
            None => {
                self.lab.press = None;
                self.lab.hover = land.under(at);
            }
        }
        drop(land);
        cx.notify();
    }

    /// A click plays from that place.
    pub(crate) fn release_land(&mut self, at: Point<Pixels>, clicks: usize, cx: &mut Context<Self>) {
        if self.lab.press.take().is_none() || self.lab.turned {
            return;
        }
        if clicks == 2 {
            self.lab.land.borrow_mut().eye_to = Eye::default();
        }
        let place = self.lab.land.borrow().time_at(at);
        let Some(study) = self.lab.study.as_ref().filter(|s| !self.lab.live && s.error.is_none()) else { return };
        if let Some(time) = place {
            let secs = f64::from(time) * study.secs;
            if self.lab.library {
                let at = study.from + secs;
                self.play_from(at);
                return cx.notify();
            }
            if !self.lab.playing {
                self.play_taste(true, cx);
            }
            self.send(Request::SeekTaste(secs));
        }
        cx.notify();
    }
}

/// Presets with a studio sound of their own.
pub fn presets(app: &MicApp) -> Vec<(String, Studio)> {
    let studio = |(name, preset): (&String, &Preset)| preset.studio.clone().map(|s| (name.clone(), s));
    app.presets.iter().filter_map(studio).collect()
}
