//! Every way a word reaches the person unasked, counted, and which of them
//! ask the list of what they left alone (`leave_alone`; `doc/agent-spec.md`
//! § What is left alone). A new door fails here until it asks, or is looked
//! at and listed with why it passes.

// Marked here too, so another scan of the code reads none of it.
#[cfg(test)]
mod doors {
    use crate::server::lock_scan::production_code;

    type Callers = &'static [(&'static str, usize)];

    /// What asks `may_raise`: the doors that hold a line.
    const ASK: Callers = &[
        (
            "crates/linggen-engine/src/engine/tools/builtin/agent_chat.rs",
            1,
        ), // an agent's message, to her or to a chat
        ("src/server/ling_events/mod.rs", 1), // Ling's events
        ("src/server/push/tick.rs", 1),       // a pushed line: its facts, then her words
        ("src/server/resident/look_again.rs", 1), // a note's time
        ("src/server/resident/spoken.rs", 1), // every finished line of a turn of hers
        ("src/server/resident/triggers.rs", 1), // a mission's fault
        ("src/server/welcome.rs", 1),         // the starter tip
        ("src/server/yinyue_moments.rs", 2),  // an unasked moment; the line back to hers
    ];

    /// What starts a line, and every place that does. The line of each turn of
    /// hers is finalized in `resident::spoken` with whether it is owed.
    const DOORS: &[(&str, Callers)] = &[
        (
            "wake_and_speak(",
            &[
                ("src/server/resident/ambient.rs", 1), // a glance: its words judged
                ("src/server/resident/look_again.rs", 1), // asks
                ("src/server/resident/offer_outcome.rs", 1), // passes: they tapped
                ("src/server/resident/triggers.rs", 3), // itself; a restart's notice, which passes; a fault, which asks
            ],
        ),
        (
            "wake_and_offer(",
            &[
                ("src/server/resident/ambient.rs", 1), // passes: a condition is a warning
                ("src/server/resident/triggers.rs", 3), // itself; a moment's; the way without offers
            ],
        ),
        (
            "wake_for_moment(",
            &[
                ("src/server/resident/triggers.rs", 1),
                ("src/server/yinyue_moments.rs", 1),
            ],
        ),
        (
            "wake_fault(",
            &[
                ("src/server/resident/mission_fact.rs", 1),
                ("src/server/resident/triggers.rs", 1),
            ],
        ),
        (
            "wake_to_tell(",
            &[
                ("src/server/resident/triggers.rs", 1),
                ("src/server/restart.rs", 1),
            ],
        ),
        (
            "run_yinyue_turn(",
            &[
                ("src/server/resident/herald.rs", 2), // passes: Ling's work, which they asked for
                ("src/server/resident/triggers.rs", 2), // an agent's message; an open turn of `wake_and_offer`
                ("src/server/resident/turn.rs", 1),
            ],
        ),
        (
            "run_moment_turn(",
            &[
                ("src/server/resident/triggers.rs", 1),
                ("src/server/resident/turn.rs", 1),
            ],
        ),
        (
            "run_home(",
            &[
                ("src/server/resident/triggers.rs", 1),
                ("src/server/resident/turn.rs", 4),
            ],
        ),
        (
            "say_event(",
            &[
                ("src/server/resident/spoken.rs", 1),
                ("src/server/tasks.rs", 1), // passes: a task's end
            ],
        ),
        (
            "reply_in_session(",
            &[
                ("src/server/chat/light.rs", 1),
                ("src/server/yinyue_moments.rs", 1),
            ],
        ),
        (
            "reply_now(",
            &[
                ("src/server/chat/light.rs", 1),
                ("src/server/resident/herald.rs", 1),
            ],
        ),
        (
            "event_line(",
            &[
                ("src/server/chat/light.rs", 1),
                ("src/server/ling_events/mod.rs", 1),
            ],
        ),
        ("ling_events::speak(", &[("src/server/welcome.rs", 2)]), // the greeting, which passes; the tip
        ("compose::write(", &[("src/server/push/tick.rs", 1)]),
        (
            "AgentEvent::AgentChat {",
            &[
                ("crates/linggen-engine/src/engine/events.rs", 1), // the event's own mapping
                (
                    "crates/linggen-engine/src/engine/tools/builtin/agent_chat.rs",
                    1,
                ),
            ],
        ),
        (
            "Owed::Yes",
            &[
                ("src/server/resident/herald.rs", 2), // Ling's work: ready or failed, waiting
                ("src/server/resident/triggers.rs", 2), // a message a person's turn sent; a condition
            ],
        ),
    ];

    /// What puts the list in a prompt: the engine's roads
    /// (`engine/prompt/left_alone_tests.rs` walks them) and the pushed line's.
    const TOLD: &[(&str, Callers)] = &[
        (
            "leave_alone::told(",
            &[
                ("crates/linggen-engine/src/engine/prompt/left_alone.rs", 1),
                ("src/server/push/tick.rs", 1),
            ],
        ),
        (
            "left_alone_note(",
            &[
                ("crates/linggen-engine/src/engine/prompt/left_alone.rs", 1),
                ("crates/linggen-engine/src/engine/prompt/mod.rs", 2), // beside a turn; a light turn
                ("crates/linggen-engine/src/engine/prompt/spoken.rs", 1), // a live voice
            ],
        ),
    ];

    /// What reads the person's own words: each door they come through opens
    /// what they raise, and one tool keeps what they ask to have left alone.
    const HEARD: &[(&str, Callers)] = &[
        (
            "left_alone::heard(",
            &[
                ("src/server/api/yinyue.rs", 1),     // typed or spoken to her avatar
                ("src/server/chat/handler.rs", 1),   // typed in a chat
                ("src/server/live_talk/rows.rs", 1), // spoken in a live talk
            ],
        ),
        ("leave_alone::heard(", &[("src/server/left_alone.rs", 1)]),
        (
            "leave_alone::leave(",
            &[(
                "crates/linggen-engine/src/engine/tools/builtin/leave_it.rs",
                1,
            )],
        ),
        (
            "their_lines()",
            &[
                ("crates/linggen-engine/src/engine/prompt/left_alone.rs", 1),
                (
                    "crates/linggen-engine/src/engine/tools/builtin/leave_it.rs",
                    1,
                ),
            ],
        ),
    ];

    fn check(needle: &str, listed: Callers) {
        let mut wrong = Vec::new();
        let all = production_code(&["src", "crates/linggen-engine/src"]);
        for (file, code) in all.into_iter().filter(|(f, _)| !f.ends_with("tests.rs")) {
            let found = code.matches(needle).count();
            let want = listed.iter().find(|(f, _)| *f == file).map_or(0, |e| e.1);
            if found != want {
                wrong.push(format!("{file}: {found} (listed {want})"));
            }
        }
        assert!(
            wrong.is_empty(),
            "`{needle}`: whatever is said unasked asks `leave_alone::may_raise`, or is listed with why it passes:\n{}",
            wrong.join("\n")
        );
    }

    #[test]
    fn the_doors_that_ask_are_the_listed_ones() {
        check("leave_alone::may_raise(", ASK);
    }

    #[test]
    fn every_way_to_speak_unasked_is_counted() {
        for (needle, listed) in DOORS {
            check(needle, listed);
        }
    }

    #[test]
    fn what_reads_their_own_words_is_counted() {
        for (needle, listed) in HEARD {
            check(needle, listed);
        }
    }

    #[test]
    fn every_prompt_told_the_list_is_counted() {
        for (needle, listed) in TOLD {
            check(needle, listed);
        }
    }
}
