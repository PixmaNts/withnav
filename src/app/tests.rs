use super::*;
use clap::CommandFactory;
use futures_util::StreamExt;

#[test]
fn cli_debug_assert() {
    Cli::command().debug_assert();
}

#[tokio::test]
async fn typed_watchdog_pause_exits_yielded_and_notice_renders() {
    let pause = kind_envelope(
        EventKind::AgentYield,
        serde_json::to_value(AgentYield {
            choices: None,
            question_call_id: None,
            actor_id: "agent:main".into(),
            turn_id: ulid::Ulid::generate(),
            question: "watchdog pause".into(),
            kind: Some("watchdog".into()),
            details: None,
        })
        .unwrap(),
    );
    assert!(
        matches!(event_to_ui(&pause), Some(UiEvent::Yielded { kind:Some(kind), .. }) if kind == "watchdog")
    );
    let mut stream = Box::pin(futures_util::stream::iter(vec![
        withnav_client::stream::StreamEvent::Connected,
        withnav_client::stream::StreamEvent::Envelope(pause),
        withnav_client::stream::StreamEvent::Envelope(turn_end_envelope(TurnEndOutcome::Yielded)),
    ]));
    assert_eq!(
        render_until_terminal(&mut stream, &mut Renderer::new(false)).await,
        EXIT_YIELDED
    );
    let notice = kind_envelope(
        EventKind::CommandResult,
        serde_json::json!({"name":"watchdog","ok":true,"data":{"message":"fallback 500 steps"}}),
    );
    assert!(
        matches!(event_to_ui(&notice), Some(UiEvent::AssistantText(text)) if text.contains("500"))
    );
}

// Given a turn that could not be saved
// When `nav run` reads what the session says of it
// Then the warning goes to stderr, never into the answer on stdout
#[test]
fn run_warns_on_stderr_that_a_turn_could_not_be_saved() {
    let notice = EventEnvelope::new(
        Ulid::generate(),
        1,
        EventKind::CommandResult,
        serde_json::json!({"name": "save", "ok": false, "error": "this turn could not be saved"}),
    );
    assert!(event_to_ui(&notice).is_none());
    assert_eq!(
        save_stderr_line(&notice).as_deref(),
        Some("\nerror: this turn could not be saved")
    );
}

#[tokio::test]
async fn stream_ordering_requires_connected_event_before_delivery() {
    use withnav_client::stream::StreamEvent;
    let events = vec![StreamEvent::Connected];
    let mut stream = Box::pin(futures_util::stream::iter(events));
    let mut connected = false;
    while let Some(event) = stream.next().await {
        if matches!(event, StreamEvent::Connected) {
            connected = true;
            break;
        }
    }
    assert!(
        connected,
        "connection gate must observe StreamEvent::Connected"
    );

    let disconnected_events = vec![StreamEvent::Disconnected];
    let mut stream = Box::pin(futures_util::stream::iter(disconnected_events));
    let mut connected = false;
    while let Some(event) = stream.next().await {
        if matches!(event, StreamEvent::Connected) {
            connected = true;
            break;
        }
    }
    assert!(
        !connected,
        "disconnected stream must not proceed to delivery"
    );
}

#[test]
fn slash_command_routing_distinguishes_commands_and_messages() {
    match crate::session::route_line("/help") {
        crate::session::Routed::Command { name, arguments } => {
            assert_eq!(name, "help");
            assert_eq!(arguments, "");
        }
        _ => panic!("expected command"),
    }

    match crate::session::route_line("/agent plan") {
        crate::session::Routed::Command { name, arguments } => {
            assert_eq!(name, "agent");
            assert_eq!(arguments, "plan");
        }
        _ => panic!("expected command"),
    }

    match crate::session::route_line("//escaped") {
        crate::session::Routed::Message(text) => {
            assert_eq!(text, "/escaped");
        }
        _ => panic!("expected message"),
    }

    match crate::session::route_line("plain text prompt") {
        crate::session::Routed::Message(text) => {
            assert_eq!(text, "plain text prompt");
        }
        _ => panic!("expected message"),
    }
}

#[test]
fn exit_codes_are_pinned() {
    assert_eq!(EXIT_DONE, 0);
    assert_eq!(EXIT_ERROR, 1);
    assert_eq!(EXIT_YIELDED, 2);
    assert_eq!(EXIT_INTERRUPTED, 130);

    // The production mapping, one row per terminal outcome.
    for (outcome, expected) in [
        (TurnEndOutcome::Done, EXIT_DONE),
        (TurnEndOutcome::Yielded, EXIT_YIELDED),
        (TurnEndOutcome::Interrupted, EXIT_INTERRUPTED),
        (TurnEndOutcome::Error, EXIT_ERROR),
    ] {
        assert_eq!(exit_code_for(&turn_end_envelope(outcome)), expected);
    }
    // A turn.end whose payload cannot be parsed is an error, not a success.
    let malformed = kind_envelope(EventKind::TurnEnd, serde_json::json!({}));
    assert_eq!(exit_code_for(&malformed), EXIT_ERROR);
}

#[test]
fn read_prompt_prefers_literal() {
    assert_eq!(read_prompt(Some("hi there".into())).unwrap(), "hi there");
}

#[test]
fn cli_lists_its_subcommands() {
    let cmd = Cli::command();
    let names: Vec<_> = cmd.get_subcommands().map(|s| s.get_name()).collect();
    for expected in ["run", "serve", "auth", "tui", "web"] {
        assert!(names.contains(&expected), "missing subcommand: {expected}");
    }
}

#[test]
fn tui_flags_parse_and_conflicts_are_enforced() {
    let cli = Cli::try_parse_from([
        "nav",
        "tui",
        "--workspace",
        "/tmp",
        "--model",
        "fast",
        "--url",
        "http://localhost",
    ]);
    assert!(cli.is_ok());
    assert!(Cli::try_parse_from(["nav", "tui", "--model", "fast", "--session", "01ABC"]).is_err());
    assert!(
        Cli::try_parse_from([
            "nav",
            "tui",
            "--models",
            "models.json",
            "--url",
            "http://localhost"
        ])
        .is_err()
    );
    let help = Cli::command().render_long_help().to_string();
    assert!(help.contains("tui"));
}

#[test]
fn web_flags_parse() {
    let cli = Cli::try_parse_from([
        "nav",
        "web",
        "--workspace",
        "/tmp/a",
        "--workspace",
        "/tmp/b",
        "--models",
        "m.json",
        "--port",
        "7399",
        "--no-open",
    ])
    .expect("parses");
    let Commands::Web(args) = cli.into_command() else {
        panic!("not the web command");
    };
    assert_eq!(
        args.workspaces,
        [PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")]
    );
    assert_eq!(args.models, Some(PathBuf::from("m.json")));
    assert_eq!(args.port, 7399);
    assert!(args.no_open);

    let Commands::Web(defaults) = Cli::try_parse_from(["nav", "web"])
        .expect("parses")
        .into_command()
    else {
        panic!("not the web command");
    };
    assert!(defaults.workspaces.is_empty());
    assert_eq!(defaults.port, 0);
    assert!(!defaults.no_open);
    assert!(Cli::try_parse_from(["nav", "web", "--port", "70000"]).is_err());
}

#[test]
fn bogus_subcommand_is_error() {
    let result = Cli::try_parse_from(["nav", "bogus-subcommand"]);
    assert!(result.is_err());
}

#[test]
fn bare_nav_opens_the_terminal_client() {
    let Commands::Tui(args) = Cli::try_parse_from(["nav"]).unwrap().into_command() else {
        panic!("not the tui command");
    };
    assert!(args.session.is_none());
    let Commands::Tui(args) = Cli::try_parse_from(["nav", "--session", "01ABC"])
        .unwrap()
        .into_command()
    else {
        panic!("not the tui command");
    };
    assert_eq!(args.session.as_deref(), Some("01ABC"));
    assert!(Cli::try_parse_from(["nav", "--model", "x", "run"]).is_err());
    assert!(Cli::try_parse_from(["nav", "tui", "--session", "01ABC"]).is_ok());
}

// --- event_to_ui render-parity ---

use crate::bus::event::{
    AgentYield as AgentYieldPayload, LlmDelta as LlmDeltaPayload, TurnEnd as TurnEndPayload,
    TurnError,
};
use crate::provider::StreamDelta;
use ulid::Ulid;

fn delta_envelope(delta: StreamDelta) -> EventEnvelope {
    let payload = LlmDeltaPayload {
        turn_id: Ulid::generate(),
        step_id: Ulid::generate(),
        delta,
    };
    EventEnvelope::new(
        Ulid::generate(),
        1,
        EventKind::LlmDelta,
        serde_json::to_value(&payload).unwrap(),
    )
}

fn kind_envelope(kind: EventKind, payload: serde_json::Value) -> EventEnvelope {
    EventEnvelope::new(Ulid::generate(), 2, kind, payload)
}

fn turn_end_envelope(outcome: TurnEndOutcome) -> EventEnvelope {
    let payload = TurnEndPayload {
        turn_id: Ulid::generate(),
        actor_id: "agent:main".into(),
        outcome,
        usage: None,
        duration_ms: 5,
        error: None,
    };
    kind_envelope(EventKind::TurnEnd, serde_json::to_value(&payload).unwrap())
}

// Given the scripted delta sequence of a simple Phase-1 run (thinking,
// text, a tool starting, more text) followed by a Done turn end
// When each envelope passes through event_to_ui
// Then the UiEvent sequence equals the Phase-1 on_delta + finish output
#[test]
fn event_to_ui_matches_phase1_on_delta_and_finish_sequence() {
    let envelopes = [
        delta_envelope(StreamDelta::Thinking {
            text: "pondering".into(),
        }),
        delta_envelope(StreamDelta::Text {
            text: "hello ".into(),
        }),
        delta_envelope(StreamDelta::ToolCallStarted {
            index: 0,
            name: "bash".into(),
        }),
        delta_envelope(StreamDelta::ToolCallArgs {
            index: 0,
            fragment: "ls".into(),
        }),
        delta_envelope(StreamDelta::Text {
            text: "world".into(),
        }),
        turn_end_envelope(TurnEndOutcome::Done),
    ];

    let ui: Vec<UiEvent> = envelopes.iter().filter_map(event_to_ui).collect();
    assert_eq!(ui.len(), 5);
    assert!(matches!(&ui[0], UiEvent::Thinking(t) if t == "pondering"));
    assert!(matches!(&ui[1], UiEvent::AssistantText(t) if t == "hello "));
    assert!(matches!(&ui[2], UiEvent::ToolStarted { name } if name == "bash"));
    // ToolCallArgs rendered nothing in Phase 1 (empty on_delta branch):
    assert!(matches!(&ui[3], UiEvent::AssistantText(t) if t == "world"));
    assert!(matches!(ui[4], UiEvent::Done));
}

// Given a turn that ended Yielded with an agent.yield carrying the question
// When the envelopes pass through event_to_ui
// Then the Yielded UiEvent carries question + kind exactly as print_yield
#[test]
fn event_to_ui_maps_agent_yield_to_the_yielded_ui_event() {
    let yield_payload = AgentYieldPayload {
        choices: None,
        question_call_id: None,
        actor_id: "agent:main".into(),
        turn_id: Ulid::generate(),
        question: "insert SD card?".into(),
        kind: Some("confirm".into()),
        details: None,
    };
    let yield_env = kind_envelope(
        EventKind::AgentYield,
        serde_json::to_value(&yield_payload).unwrap(),
    );
    // The Phase-1 finish() rendered Yielded from agent.yield, and the
    // turn.end{yielded} itself carried no additional UiEvent:
    let turn_end_env = kind_envelope(
        EventKind::TurnEnd,
        serde_json::to_value(&TurnEndPayload {
            turn_id: yield_payload.turn_id,
            actor_id: "agent:main".into(),
            outcome: TurnEndOutcome::Yielded,
            usage: None,
            duration_ms: 9,
            error: None,
        })
        .unwrap(),
    );

    assert!(matches!(
        event_to_ui(&yield_env),
        Some(UiEvent::Yielded { question, kind })
            if question == "insert SD card?" && kind.as_deref() == Some("confirm")
    ));
    assert!(event_to_ui(&turn_end_env).is_none());
}

// Given the lifecycle events with no Phase-1 rendering
// When they pass through event_to_ui
// Then none produces a UiEvent
#[test]
fn event_to_ui_returns_none_for_unrendered_kinds() {
    let session_env = kind_envelope(EventKind::SessionStart, serde_json::json!({}));
    let state_env = kind_envelope(EventKind::AgentState, serde_json::json!({}));
    let message_env = kind_envelope(EventKind::MessageReceived, serde_json::json!({}));
    assert!(event_to_ui(&session_env).is_none());
    assert!(event_to_ui(&state_env).is_none());
    assert!(event_to_ui(&message_env).is_none());
}

// Given an interrupted or errored turn end
// When it passes through event_to_ui
// Then no UiEvent is produced (Phase-1 printed those to stderr, not render)
#[test]
fn event_to_ui_maps_interrupted_and_error_turn_ends_to_none() {
    for outcome in [TurnEndOutcome::Interrupted, TurnEndOutcome::Error] {
        let env = kind_envelope(
            EventKind::TurnEnd,
            serde_json::to_value(&TurnEndPayload {
                turn_id: Ulid::generate(),
                actor_id: "agent:main".into(),
                outcome,
                usage: None,
                duration_ms: 3,
                error: Some(TurnError {
                    code: "provider".into(),
                    message: "boom".into(),
                }),
            })
            .unwrap(),
        );
        assert!(
            event_to_ui(&env).is_none(),
            "{outcome:?} rendered to stderr in Phase 1"
        );
    }
}

#[test]
fn the_html_converter_subcommand_is_hidden_but_parses() {
    let help = Cli::command().render_long_help().to_string();
    assert!(!help.contains("internal-html-convert"));
    assert!(Cli::try_parse_from(["nav", "internal-html-convert", "--format", "text"]).is_ok());
    assert!(Cli::try_parse_from(["nav", "internal-html-convert", "--format", "html"]).is_err());
}
