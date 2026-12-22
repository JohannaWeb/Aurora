use super::*;
use crate::media::mse::{LoadUpdate, MediaTickUpdate};

type Element = MediaElement<u32>;

/// Runs the effects and tasks, and returns the events, player commands and
/// settled promises in order.
fn run(element: &mut Element) -> String {
    let mut log: Vec<String> = Vec::new();
    let mut tasks = std::collections::VecDeque::new();
    loop {
        for effect in element.take_effects() {
            match effect {
                Effect::Schedule(id) => tasks.push_back(id),
                Effect::Settle(plays, error) => log.push(settled(&plays, error)),
                Effect::Autoplay => element.autoplay(),
                Effect::Player(command) => log.push(format!("<{command:?}>")),
                Effect::SelectResource(_) => log.push("<select>".into()),
                Effect::Fetch => log.push("<fetch>".into()),
                Effect::Detach => log.push("<detach>".into()),
            }
        }
        // Effects of a step come before any task.
        if !element.effects.is_empty() {
            continue;
        }
        let Some(id) = tasks.pop_front() else {
            return log.join(" ");
        };
        match element.take_task(id) {
            Some(Task::Fire(event)) => log.push(event.into()),
            Some(Task::Playing(plays)) => {
                log.push("playing".into());
                log.push(settled(&plays, None));
            }
            Some(Task::Resolve(plays)) => log.push(settled(&plays, None)),
            Some(Task::Paused(plays)) => {
                log.push("timeupdate pause".into());
                log.push(settled(&plays, Some(ABORT_ERROR)));
            }
            Some(Task::PauseAtEnd) => {
                if let Some(plays) = element.pause_at_end() {
                    log.push("pause".into());
                    log.push(settled(&plays, Some(ABORT_ERROR)));
                }
            }
            Some(Task::NotSupported { plays, message }) => {
                element.not_supported(message);
                log.push("error".into());
                log.push(settled(&plays, Some(NOT_SUPPORTED_ERROR)));
            }
            Some(Task::Attach) => log.push("<attach>".into()),
            Some(Task::SourceFailed) => log.push("<source failed>".into()),
            None => {}
        }
        log.retain(|entry| !entry.is_empty());
    }
}

fn settled(plays: &[u32], error: Option<&str>) -> String {
    plays
        .iter()
        .map(|play| format!("{play}:{}", error.unwrap_or("ok")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn update() -> MediaTickUpdate {
    MediaTickUpdate {
        frame: None,
        current_time: 0.0,
        video_width: 0,
        video_height: 0,
        dimensions_changed: false,
        timeupdate_due: false,
        newly_ended: false,
        ready_state: None,
        seek_completed: false,
        at_end: false,
        loading: None,
        load: LoadUpdate::default(),
    }
}

/// An element with a 10 s resource that is ready to play through.
fn loaded() -> Element {
    let mut element = Element::new(false);
    element.load(false);
    element.resource_selected(false);
    element.set_duration(10.0);
    element.set_ready_state(ReadyState::EnoughData);
    assert_eq!(
        run(&mut element),
        "<select> loadstart durationchange loadedmetadata loadeddata canplay canplaythrough"
    );
    element
}

fn playing() -> Element {
    let mut element = loaded();
    element.play(0);
    assert_eq!(run(&mut element), "<Play> play playing 0:ok");
    element
}

#[test]
fn a_play_promise_settles_with_what_became_of_it() {
    // Paused before there was anything to play.
    let mut element = Element::new(false);
    element.load(false);
    element.resource_selected(false);
    element.play(1);
    element.pause();
    assert_eq!(
        run(&mut element),
        "<select> <Play> <Pause> loadstart play waiting timeupdate pause 1:AbortError"
    );

    // Superseded by another load, even with `playing` already on its way.
    element.play(2);
    element.load(false);
    assert_eq!(
        run(&mut element),
        "<Play> <detach> 2:AbortError <select> emptied"
            .replace("emptied", "abort emptied")
            .as_str()
    );
    let mut element = loaded();
    element.play(3);
    element.load(false);
    assert_eq!(
        run(&mut element),
        "<Play> 3:ok <detach> <select> abort emptied"
    );

    // Playing already, or nothing to play.
    let mut element = playing();
    element.play(4);
    assert_eq!(run(&mut element), "<Play> 4:ok");
    let mut element = Element::new(false);
    element.load(false);
    element.resource_selected(false);
    element.play(5);
    element.load_failed("no");
    assert_eq!(
        run(&mut element),
        "<select> <Play> loadstart play waiting error 5:NotSupportedError <detach>"
    );
    assert!(!element.paused);
    element.play(6);
    assert_eq!(run(&mut element), "6:NotSupportedError");
}

#[test]
fn loading_something_else_resets_the_element() {
    let mut element = playing();
    element.set_size((640, 360));
    element.set_default_rate(2.0);
    element.follow(
        &MediaTickUpdate {
            current_time: 3.0,
            ..update()
        },
        false,
    );
    element.load(false);
    assert_eq!(
        run(&mut element),
        "<detach> <Rate(2.0)> <select> abort emptied timeupdate ratechange"
    );
    assert!(element.paused && element.duration.is_nan());
    assert_eq!(
        (element.current_time(), element.size, element.ready_state),
        (0.0, (0, 0), ReadyState::Nothing)
    );
    assert_eq!(element.network_state, NetworkState::NoSource);

    // Nothing was loaded before, so there is nothing to abort.
    let mut element = Element::new(false);
    element.load(true);
    assert_eq!(run(&mut element), "<select>");
}

#[test]
fn the_end_pauses_unless_the_element_loops() {
    let end = MediaTickUpdate {
        current_time: 10.0,
        newly_ended: true,
        timeupdate_due: true,
        ..update()
    };
    let mut element = playing();
    element.follow(&end, false);
    assert_eq!(run(&mut element), "timeupdate pause <Pause> ended");
    assert!(element.ended && element.paused);

    element.play(1);
    assert_eq!(run(&mut element), "<Seek(0.0)> <Play> seeking play waiting");
    element.follow(
        &MediaTickUpdate {
            seek_completed: true,
            ready_state: Some(ReadyState::EnoughData),
            ..update()
        },
        false,
    );
    assert_eq!(
        run(&mut element),
        "timeupdate seeked canplay playing 1:ok canplaythrough"
    );

    // Playing on from an `ended` listener's point of view: not paused again.
    element.follow(&end, false);
    element.play(2);
    assert!(run(&mut element).starts_with("<Seek(0.0)> <Play> timeupdate ended seeking"));
    assert!(!element.paused);

    let mut element = playing();
    element.follow(&end, true);
    assert_eq!(
        run(&mut element),
        "<Seek(0.0)> <Play> seeking timeupdate waiting"
    );
    assert!(!element.ended && !element.paused);
}

#[test]
fn a_position_set_before_loading_is_where_playback_starts() {
    let mut element = Element::new(false);
    element.set_current_time(3.0);
    element.load(false);
    element.resource_selected(false);
    assert_eq!((element.current_time(), element.seeking), (3.0, false));
    element.set_duration(10.0);
    element.set_ready_state(ReadyState::EnoughData);
    assert_eq!(
        run(&mut element),
        "<select> <Seek(3.0)> loadstart durationchange loadedmetadata seeking"
    );
    assert_eq!(
        (element.current_time(), element.seeking, element.ready_state),
        (3.0, true, ReadyState::Metadata)
    );
    element.follow(
        &MediaTickUpdate {
            current_time: 3.0,
            seek_completed: true,
            ready_state: Some(ReadyState::EnoughData),
            ..update()
        },
        false,
    );
    assert_eq!(
        run(&mut element),
        "loadeddata timeupdate seeked canplay canplaythrough"
    );
}

#[test]
fn autoplay_is_for_muted_media_that_script_left_alone() {
    let ready = |muted, touch: fn(&mut Element)| {
        let mut element = Element::new(muted);
        element.load(false);
        element.resource_selected(false);
        touch(&mut element);
        element.set_ready_state(ReadyState::EnoughData);
        run(&mut element);
        !element.paused
    };
    assert!(ready(true, |_| {}));
    assert!(ready(false, |element| element.set_volume(0.0)));
    assert!(!ready(false, |_| {}));
    assert!(!ready(true, |element| element.pause()));
}

#[test]
fn preload_none_waits_for_play_or_load() {
    let mut element = Element::new(false);
    element.load(false);
    element.resource_selected(true);
    element.fetch(true, false);
    assert_eq!(run(&mut element), "<select> loadstart suspend");
    assert_eq!(element.network_state, NetworkState::Idle);
    element.play(1);
    assert_eq!(run(&mut element), "<fetch> <Play> play waiting");
    assert_eq!(element.network_state, NetworkState::Loading);
    element.load_failed("no");
    assert_eq!(run(&mut element), "<source failed>");

    element.load(true);
    element.resource_selected(false);
    element.fetch(true, false);
    assert!(run(&mut element).contains("<fetch>"));
}
