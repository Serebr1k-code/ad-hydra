use super::app::{Args, Command, Mode};
use clap::Parser as _;

fn mode_of(args: &Args) -> Mode {
    match &args.command {
        Command::Serve { mode, .. } => *mode,
        _ => panic!("not serve"),
    }
}

#[test]
fn mode_defaults_to_full_and_accepts_farm() {
    let full = Args::try_parse_from(["hydra-core", "serve"]).unwrap();
    let farm = Args::try_parse_from(["hydra-core", "serve", "--mode", "farm"]).unwrap();
    assert_eq!(mode_of(&full), Mode::Full);
    assert_eq!(mode_of(&farm), Mode::Farm);
    assert!(Args::try_parse_from(["hydra-core", "serve", "--mode", "other"]).is_err());
}
