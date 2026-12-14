//! Forward-only schema migrations, embedded in the binary and run on startup. Never edit a released migration;
//! add a new one.

use sea_orm_migration::prelude::*;

mod m20261105_000001_initial;
mod m20261106_000002_tags;
mod m20261107_000003_blockers;
mod m20261108_000004_saved_views;
mod m20261109_000005_parameters;
mod m20261110_000006_audit_entity;
mod m20261111_000007_sign_in_attempts;
mod m20261111_000008_exact_email;
mod m20261112_000009_handles;
mod m20261113_000010_need;
mod m20261114_000011_item_creator;
mod m20261115_000012_item_closer;
mod m20261116_000013_oauth;
mod m20261117_000014_token_family_device;
mod m20261118_000015_item_kind_and_stage;
mod m20261119_000016_invite_links;
mod m20261120_000017_item_steps;
mod m20261121_000018_heap_context;
mod m20261122_000019_long_text_on_mysql;
mod m20261123_000020_item_questions;
mod m20261124_000021_item_turns;
mod m20261125_000022_password_reset_links;
mod m20261126_000023_item_runs;
mod m20261127_000024_item_arrives_at;
mod m20261128_000025_item_comments;
mod m20261129_000026_reviews_and_redo;
mod m20261130_000027_item_origin;
mod m20261201_000028_blocked_reason;
mod m20261201_000029_item_split;
mod m20261202_000030_run_tool_times;
mod m20261203_000031_step_origin;
mod m20261204_000032_oidc;
mod m20261205_000033_heap_priorities;
mod m20261206_000034_heap_origin;
mod m20261207_000035_personal_tokens;
mod m20261208_000036_reply_changed;
mod m20261209_000037_run_reached;
mod m20261210_000038_turn_send;
mod m20261211_000039_tag_order;
mod m20261212_000040_run_agent_tool;
mod m20261213_000041_team_tags;
mod m20261213_000042_oidc_sign_in_groups;
mod m20261214_000043_scim;
mod m20261215_000044_provider_logout;
mod m20261216_000045_item_former_handles;
mod m20261217_000046_tag_merges;
mod m20261218_000047_email_change_links;
mod m20261219_000048_turn_watches;
mod m20261220_000049_email_confirmations;
mod m20261221_000050_team_parameters;
mod m20261222_000051_revoke_reasons;
mod m20261223_000052_tag_colors;
mod m20261224_000053_heap_parameter_tags;
mod m20261225_000054_operators;
mod m20261226_000055_item_placement;
mod m20261227_000056_comment_runs;
mod m20261228_000057_default_heap;
mod m20261229_000058_agent_heaps;
mod m20261230_000059_heap_parents;
mod m20261231_000060_take_back_unrecorded_turns;
mod m20270101_000061_documents;
mod m20270102_000062_document_comments;
mod m20270103_000063_document_images;
mod m20270104_000064_question_documents;
mod m20270105_000065_team_root_heaps;
mod m20270106_000066_agents;
mod m20270107_000067_agent_removed_at;
mod m20270108_000068_item_opening;
mod m20270109_000069_heap_links;
mod m20270110_000070_run_comments_shown;
mod m20270111_000071_users_unconfirmed_since_index;
mod m20270112_000072_identity_synced_issued_at;
mod m20270113_000073_step_authors;
mod m20270114_000074_step_editors;
mod m20270115_000075_audit_log_actor_index;
mod m20270116_000076_team_add_blocks;
mod m20270117_000077_oauth_signed_in_at;
mod m20270118_000078_revoke_links_older_than_removals;
mod m20270119_000079_notifications;
mod m20270120_000080_run_review;
mod m20270121_000081_run_limits;
mod m20270122_000082_tick_and_jira_account;
mod m20270123_000083_jira_links;
mod m20270124_000084_jira_fields;
mod m20270125_000085_jira_comments;
mod m20270126_000086_jira_description_hashes;
mod m20270127_000087_jira_poll_tried_at;
mod m20270128_000088_jira_outbox_moved_out;
mod m20270129_000089_jira_comments_wait;
mod m20270130_000090_jira_outbox_bulk;

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![
            Box::new(m20261105_000001_initial::Migration),
            Box::new(m20261106_000002_tags::Migration),
            Box::new(m20261107_000003_blockers::Migration),
            Box::new(m20261108_000004_saved_views::Migration),
            Box::new(m20261109_000005_parameters::Migration),
            Box::new(m20261110_000006_audit_entity::Migration),
            Box::new(m20261111_000007_sign_in_attempts::Migration),
            Box::new(m20261111_000008_exact_email::Migration),
            Box::new(m20261112_000009_handles::Migration),
            Box::new(m20261113_000010_need::Migration),
            Box::new(m20261114_000011_item_creator::Migration),
            Box::new(m20261115_000012_item_closer::Migration),
            Box::new(m20261116_000013_oauth::Migration),
            Box::new(m20261117_000014_token_family_device::Migration),
            Box::new(m20261118_000015_item_kind_and_stage::Migration),
            Box::new(m20261119_000016_invite_links::Migration),
            Box::new(m20261120_000017_item_steps::Migration),
            Box::new(m20261121_000018_heap_context::Migration),
            Box::new(m20261122_000019_long_text_on_mysql::Migration),
            Box::new(m20261123_000020_item_questions::Migration),
            Box::new(m20261124_000021_item_turns::Migration),
            Box::new(m20261125_000022_password_reset_links::Migration),
            Box::new(m20261126_000023_item_runs::Migration),
            Box::new(m20261127_000024_item_arrives_at::Migration),
            Box::new(m20261128_000025_item_comments::Migration),
            Box::new(m20261129_000026_reviews_and_redo::Migration),
            Box::new(m20261130_000027_item_origin::Migration),
            Box::new(m20261201_000028_blocked_reason::Migration),
            Box::new(m20261201_000029_item_split::Migration),
            Box::new(m20261202_000030_run_tool_times::Migration),
            Box::new(m20261203_000031_step_origin::Migration),
            Box::new(m20261204_000032_oidc::Migration),
            Box::new(m20261205_000033_heap_priorities::Migration),
            Box::new(m20261206_000034_heap_origin::Migration),
            Box::new(m20261207_000035_personal_tokens::Migration),
            Box::new(m20261208_000036_reply_changed::Migration),
            Box::new(m20261209_000037_run_reached::Migration),
            Box::new(m20261210_000038_turn_send::Migration),
            Box::new(m20261211_000039_tag_order::Migration),
            Box::new(m20261212_000040_run_agent_tool::Migration),
            Box::new(m20261213_000041_team_tags::Migration),
            Box::new(m20261213_000042_oidc_sign_in_groups::Migration),
            Box::new(m20261214_000043_scim::Migration),
            Box::new(m20261215_000044_provider_logout::Migration),
            Box::new(m20261216_000045_item_former_handles::Migration),
            Box::new(m20261217_000046_tag_merges::Migration),
            Box::new(m20261218_000047_email_change_links::Migration),
            Box::new(m20261219_000048_turn_watches::Migration),
            Box::new(m20261220_000049_email_confirmations::Migration),
            Box::new(m20261221_000050_team_parameters::Migration),
            Box::new(m20261222_000051_revoke_reasons::Migration),
            Box::new(m20261223_000052_tag_colors::Migration),
            Box::new(m20261224_000053_heap_parameter_tags::Migration),
            Box::new(m20261225_000054_operators::Migration),
            Box::new(m20261226_000055_item_placement::Migration),
            Box::new(m20261227_000056_comment_runs::Migration),
            Box::new(m20261228_000057_default_heap::Migration),
            Box::new(m20261229_000058_agent_heaps::Migration),
            Box::new(m20261230_000059_heap_parents::Migration),
            Box::new(m20261231_000060_take_back_unrecorded_turns::Migration),
            Box::new(m20270101_000061_documents::Migration),
            Box::new(m20270102_000062_document_comments::Migration),
            Box::new(m20270103_000063_document_images::Migration),
            Box::new(m20270104_000064_question_documents::Migration),
            Box::new(m20270105_000065_team_root_heaps::Migration),
            Box::new(m20270106_000066_agents::Migration),
            Box::new(m20270107_000067_agent_removed_at::Migration),
            Box::new(m20270108_000068_item_opening::Migration),
            Box::new(m20270109_000069_heap_links::Migration),
            Box::new(m20270110_000070_run_comments_shown::Migration),
            Box::new(m20270111_000071_users_unconfirmed_since_index::Migration),
            Box::new(m20270112_000072_identity_synced_issued_at::Migration),
            Box::new(m20270113_000073_step_authors::Migration),
            Box::new(m20270114_000074_step_editors::Migration),
            Box::new(m20270115_000075_audit_log_actor_index::Migration),
            Box::new(m20270116_000076_team_add_blocks::Migration),
            Box::new(m20270117_000077_oauth_signed_in_at::Migration),
            Box::new(m20270118_000078_revoke_links_older_than_removals::Migration),
            Box::new(m20270119_000079_notifications::Migration),
            Box::new(m20270120_000080_run_review::Migration),
            Box::new(m20270121_000081_run_limits::Migration),
            Box::new(m20270122_000082_tick_and_jira_account::Migration),
            Box::new(m20270123_000083_jira_links::Migration),
            Box::new(m20270124_000084_jira_fields::Migration),
            Box::new(m20270125_000085_jira_comments::Migration),
            Box::new(m20270126_000086_jira_description_hashes::Migration),
            Box::new(m20270127_000087_jira_poll_tried_at::Migration),
            Box::new(m20270128_000088_jira_outbox_moved_out::Migration),
            Box::new(m20270129_000089_jira_comments_wait::Migration),
            Box::new(m20270130_000090_jira_outbox_bulk::Migration),
        ]
    }
}
