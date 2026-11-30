//! Every integration test of this crate, as one binary: each file here is
//! a module (run one with `cargo test -p factoryd --test all <module>::`).
//! One binary links and starts far faster than one per file. A test that
//! needs a process of its own stays a file of its own in tests/ (tls.rs:
//! it checks rustls's process-wide default).

#[path = "../common/mod.rs"]
mod common;

mod account_page_approvals;
mod account_status;
mod accounts;
mod admin_conversations;
mod agent_safety;
mod agents;
mod allow_once;
mod allowlist;
mod app_access;
mod app_board;
mod app_cards;
mod app_files;
mod app_data;
mod app_links;
// Not on Windows: the user-apps worker is reached over a Unix socket.
#[cfg(unix)]
mod app_grants;
mod app_pins;
mod app_update;
mod app_views;
mod apps;
mod archive;
mod ask_each_time;
mod asks;
mod aws;
mod aws_stack;
mod aws_template;
mod browser_image_gate;
#[cfg(target_os = "macos")]
mod browser_runner_mac;
mod build_caches;
mod card_thread;
mod card_update;
mod changelog;
mod channel;
mod characters;
mod chats;
mod checklist_chains;
mod checklist_replies;
mod checklist_stale;
mod checklist_waits;
mod claktory_account;
mod cli;
mod cloudflare;
mod code_sightings;
// A card doesn't run a command on Windows yet; it says so.
#[cfg(unix)]
mod command_cards;
mod commands;
#[cfg(unix)]
mod computer_cards;
#[cfg(unix)]
mod computer_hosts;
#[cfg(unix)]
mod computer_requests;
#[cfg(unix)]
mod computer_resources;
#[cfg(unix)]
mod computer_ssh;
#[cfg(unix)]
mod computer_unreached;
mod computers;
mod comments;
mod config_note;
mod connectors;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod containment_card;
mod containment_default;
mod credit;
mod database;
mod delivery_gate;
mod device_activity;
mod device_allow;
mod devices;
mod diagnostics;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod docker_asking;
mod engine;
mod enroll;
mod events;
mod explorer;
mod extensions;
mod factory_manual;
mod feed;
mod feed_up;
mod find;
mod fallback;
mod focus_layout;
mod focus_mode;
mod folders;
mod fork;
mod gemini;
mod given_up;
mod grants;
mod grants_local;
mod heavy;
mod grok;
// Not on Windows: it ends tasks by their process groups; Windows' jobs are `common::cleanup`'s.
#[cfg(unix)]
mod harness;
mod held_answers;
mod hidden_characters;
mod hidden_values;
mod highlight;
mod history;
#[cfg(unix)]
mod homebrew;
#[cfg(unix)]
mod host_claktories;
#[cfg(unix)]
mod host_gate;
mod identity;
mod ink;
mod ink_layers;
mod idle_compaction;
mod image_files;
mod image_generate;
mod keep_awake;
mod land_queue;
mod leads;
mod links;
mod login;
mod logins;
mod map;
mod members;
mod messaging_only;
mod model_upgrades;
mod models_ext;
mod monitors;
// Moving a Claktory isn't on Windows yet (move_run::NOT_ON_WINDOWS).
#[cfg(unix)]
mod move_app;
// Not on Windows: moving isn't on Windows yet.
#[cfg(unix)]
mod move_export;
// Not on Windows: moving isn't on Windows yet.
#[cfg(unix)]
mod move_import;
// Not on Windows: moving isn't on Windows yet.
#[cfg(unix)]
mod move_receive;
#[cfg(unix)]
mod move_rivet;
mod needs_you;
mod no_pipe_mark;
mod notify;
mod old_databases;
mod old_values_hidden;
mod onboarding;
mod open_filling_window;
mod org_apps;
mod org_apps_e2e;
mod openrouter_models;
mod org_bootstrap;
mod org_contained;
#[cfg(unix)]
mod org_create;
#[cfg(unix)]
mod org_deploy;
mod org_person_pieces;
mod org_door;
mod org_requests;
mod org_revocation;
mod org_settings;
mod org_share;
mod origin;
mod owner_devices;
mod paced;
mod pairing_withdraw;
mod panel_reads;
mod panels;
mod patches;
mod person;
mod pins;
mod pipe_approval_card;
mod pipe_cards;
mod pipe_groups;
mod pipe_link;
mod pipe_trust_card;
mod pipe_websites;
mod pipes;
mod pipes_bound;
mod pipes_curator;
mod pipes_identity;
mod pipes_lead;
mod pipes_liaison;
mod pipes_quarantine;
mod pipes_report_types;
mod pipes_refused_hidden;
mod pipes_reports;
mod pipes_review;
mod pipes_sealed;
mod pipes_senders;
mod pipes_spend;
mod presentation;
mod previews;
mod project_brief;
mod project_groups;
mod project_order;
mod projects_sidebar;
mod proposal_grants;
mod proposals;
mod provenance;
mod protected;
mod protocol;
mod provider_models;
mod provider_outages;
mod provider_requests;
mod provider_waits;
mod providers;
mod push_fcm;
mod qa_provider;
mod quiet;
mod quiet_hours;
mod remote;
mod remote_lookup;
mod replied;
mod replies;
mod report_reply;
mod resume;
mod review_items;
mod review_since;
mod resources;
mod rivet_actions;
mod rivet_cards;
mod rooms;
mod save_as;
mod sandboxed;
mod sandboxed_linux;
mod seals;
mod secret_cards;
mod secret_grants;
mod secret_guessing;
mod secret_hiding;
mod secret_kept_hidden;
mod secrets_generate;
mod secrets_import;
mod settings;
mod shortcuts;
mod seats;
mod sign_in_origins;
mod sign_ins;
mod sign_ins_hidden;
mod sketches;
mod slow_reads;
mod sounds;
// Not on Windows: its helper is stood in for by shell scripts.
#[cfg(unix)]
mod speech;
mod stack;
mod start_over;
mod stream_hidden;
mod suggest_talk;
mod supervisor;
mod swarm;
mod tasks;
mod team_status;
mod test_person;
mod tool_details;
mod traffic;
mod transcript_load;
mod transcript_save;
mod transcript_seals;
mod transcript_pages;
mod trees;
mod unload;
mod update;
mod update_requests;
mod uploads;
mod urgent_alerts;
mod usage_report;
mod usage_switch;
mod usage_waits;
mod vault;
mod vault_running;
mod viewer;
mod windows_app;
mod withdraw;
mod workspace;
