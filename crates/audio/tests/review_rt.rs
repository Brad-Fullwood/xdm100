//! REVIEW-PROOF rt: what the real-time thread of the studio filter asks the memory allocator for.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
use xdm100_audio::studio::StudioChain;
use xdm100_core::studio::Studio;

thread_local!(static COUNT: Cell<Option<usize>> = const { Cell::new(None) });

struct Counting;

fn count() {
    let _ = COUNT.try_with(|c| c.set(c.get().map(|n| n + 1)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        count();
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn counted(work: impl FnOnce()) -> usize {
    COUNT.with(|c| c.set(Some(0)));
    work();
    COUNT.with(|c| c.take()).unwrap()
}

fn everything() -> Studio {
    let mut studio = Studio::default().complete();
    studio.on = true;
    (studio.clean.on, studio.deess.on, studio.eq.on, studio.steady.on) = (true, true, true, true);
    studio
}

#[test]
fn review_proof_the_chain_allocates_nothing_once_it_runs() {
    let (mut chain, studio) = (StudioChain::prepared(), everything());
    let sound: Vec<f32> = (0..256).map(|i| (i as f32 * 0.05).sin() * 0.1).collect();
    let mut run = |chain: &mut StudioChain, blocks: usize| {
        let mut block = sound.clone();
        let mut most = 0;
        for _ in 0..blocks {
            block.copy_from_slice(&sound);
            most += counted(|| chain.process(&mut block, &studio));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        most
    };
    let (first, later) = (run(&mut chain, 100), run(&mut chain, 400));
    assert_eq!((first, later), (0, 0), "calls to the allocator in the first 100 blocks and in the next 400");
}

#[test]
fn review_proof_taking_over_a_turned_dial_allocates_nothing() {
    // What the callback does with a changed sound: `now.clone_from(&sound)`.
    let mut now = xdm100_audio::filter::FilterSound { studio: everything(), ..Default::default() };
    let mut turned = now.clone();
    turned.studio.clean.amount = 12.0;
    let n = counted(|| now.clone_from(&turned));
    assert_eq!(n, 0, "calls to the allocator for one step of a dial");
}
