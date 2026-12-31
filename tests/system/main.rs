//! Hermetic system tests (doc/test-design.md § 2):
//!
//!   cargo nextest run --features test-support --test system
//!   (or ./scripts/check.sh system)
//!
//! Each test builds its own world — the fixture home (tests/fixtures/home)
//! in a fresh root, the fake model and the built `ling` (which hosts its own
//! memory) — and throws it away. Nothing touches ~/.linggen or ports 9527/9528
//! (`support::guard`). A failed test keeps its world and prints where;
//! `LINGGEN_SYSTEM_KEEP=1` keeps every one.

mod account_data;
mod account_memory;
mod account_sessions;
mod account_stores;
mod account_switch;
mod agent_files;
mod app_door;
mod app_index;
mod app_share;
mod app_work;
mod assets;
mod background;
mod browser_tools;
mod claude_rules;
mod cloud_voice;
mod day_places;
mod day_session;
mod delegate;
mod door;
mod event_speech;
mod event_speech_people;
mod drawing;
mod fixtures;
mod frame_account;
mod held_tasks;
mod host_gate;
mod heralds;
mod home_entries;
mod kept_moments;
mod hearing;
mod mac_tools;
mod memory_ops;
mod met;
mod model_kinds;
mod lagging_peer;
mod moment_offers;
mod leftovers;
mod ling_events;
mod live_talk;
mod live_token;
mod missions;
mod notes;
mod page_press;
mod peer_sessions;
mod person_lan;
mod pictures;
mod place_rules;
mod place_tools;
mod plan;
mod presence;
mod prompt;
mod providers;
mod uses;
mod purchase_thanks;
mod reading;
mod restart;
mod rooms;
mod runs;
mod sessions;
mod shared_table;
mod step_limit;
mod tool_card;
mod turn_entrance;
mod skills;
mod spoken_line;
mod spend;
mod support;
mod unprompted;
mod voice_prompt;
mod voice_seen;
mod welcome;
mod workspace;
