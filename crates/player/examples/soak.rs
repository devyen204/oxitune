// Run with a local file longer than the requested duration. Only this player is muted.
use oxitune_player::Player;
use std::{
    env,
    path::Path,
    thread,
    time::{Duration, Instant},
};

fn main() {
    let args: Vec<_> = env::args().collect();
    let path = Path::new(&args[1]).canonicalize().unwrap();
    let seconds: u64 = args[2].parse().unwrap();
    let mut player = Player::new().expect("audio output required");
    player.set_volume(0.0);
    player.play_file(&path).unwrap();
    let start = Instant::now();
    let mut previous = Duration::ZERO;
    println!("pid={}", std::process::id());
    for tick in 1..=seconds {
        thread::sleep(Duration::from_secs(tick).saturating_sub(start.elapsed()));
        let position = player.position().expect("lost playback");
        assert!(!player.is_finished(), "early end at {tick}s");
        assert!(position > previous, "stalled at {tick}s: {position:?}");
        if tick <= 5 || tick % 60 == 0 || tick == seconds {
            println!(
                "elapsed={:.2} position={:.2}",
                start.elapsed().as_secs_f64(),
                position.as_secs_f64()
            );
        }
        previous = position;
    }
    player.stop();
    println!("complete");
}
