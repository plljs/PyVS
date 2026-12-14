//! PoemAI GUI 应用构建器。

use crate::commands::{
    account, agent, ask_user_question, attachment, cache, clipboard, config, core, environment,
    i18n, ide_diff, mcp_runtime, memory, message, permissions_config, plugin_marketplace, prompts,
    sandbox_config, session, slash_command, task,
};
use tauri::{
    AppHandle, Manager, WindowEvent,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

pub(crate) fn local_services_script(action: &str) {
    match action {
        "start" => crate::memos_services::start(),
        "stop" => crate::memos_services::stop(),
        _ => {}
    }
}

fn flush_pending_gui_drafts(app: &AppHandle) {
    let Some(state) = app.try_state::<crate::state::GuiState>() else {
        return;
    };
    // Flush in-memory streaming snapshots first; the session list only sees
    // the last canonical checkpoint and can otherwise miss the final events.
    crate::commands::core::flush_active_query_drafts(&state.runtime.session_handler);
    // Completed mutations are already committed synchronously. Reading and
    // rewriting every historical session here can persist recovery fallbacks
    // as new activity and unnecessarily rewrite unrelated workspaces.
}

pub(crate) fn shutdown_mcp_for_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<crate::state::GuiState>() else {
        return;
    };
    state.runtime.shutdown_memory_workers();
    state.cron.lock().unwrap().shutdown();
    state.runtime.shutdown_mcp_runtimes();
    eprintln!("[gui-runtime] MCP providers shut down");
}

/// 构建 Tauri 应用。
pub fn build_app() -> Result<tauri::App<tauri::Wry>, Box<dyn std::error::Error>> {
    let builder = tauri::Builder::default();
    #[cfg(windows)]
    let builder = builder.any_thread();

    builder
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            local_services_script("start");
            let app_handle = app.handle().clone();
            let state = crate::state::GuiState::new(app_handle);
            app.manage(state);
            // 已启用的插件（含 MCP 与软件插件）随应用启动自动连接。
            crate::commands::mcp_runtime::start_software_plugins(&app.state::<crate::state::GuiState>());
            crate::commands::plugin_host_mailbox::start(app.handle().clone());
            crate::commands::mcp_runtime::install_mcp_consent_prompter(app.handle().clone());
            crate::commands::ask_user_question::register_app_handle(app.handle().clone());
            crate::mobile_relay::init(app.handle().clone());
            crate::model_sync_push::schedule_push();
            crate::cron_runtime::start(app.handle());

            // 系统托盘
            // 托盘菜单：打开 | 设置 | 关于 | 退出
            let show_item = MenuItem::with_id(app, "tray_show", "打开 PoemAI", true, None::<&str>)?;
            let settings_item =
                MenuItem::with_id(app, "tray_settings", "设置", true, None::<&str>)?;
            let about_item = MenuItem::with_id(app, "tray_about", "关于", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "tray_quit", "退出", true, None::<&str>)?;
            let tray_menu =
                Menu::with_items(app, &[&show_item, &settings_item, &about_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&tray_menu)
                .tooltip("PoemAI")
                .on_menu_event(move |app: &AppHandle<_>, event| {
                    let open_main = |app: &AppHandle<_>| {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    };
                    match event.id.0.as_ref() {
                        "tray_show" => {
                            open_main(app);
                        }
                        "tray_settings" => {
                            open_main(app);
                            use tauri::Emitter;
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.emit("open-settings-modal", ());
                            }
                        }
                        "tray_about" => {
                            open_main(app);
                            use tauri::Emitter;
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.emit("show-about-modal", ());
                            }
                        }
                        "tray_quit" => {
                            flush_pending_gui_drafts(app);
                            shutdown_mcp_for_exit(app);
                            app.exit(0);
                        }
                        _ => {}
                    }
                })
                .on_tray_icon_event({
                    let app_handle = app.handle().clone();
                    move |tray, event| {
                        // 左键单击托盘图标直接恢复窗口，方便关闭到托盘后找回。
                        if let tauri::tray::TrayIconEvent::Click {
                            button: tauri::tray::MouseButton::Left,
                            button_state: tauri::tray::MouseButtonState::Up,
                            ..
                        } = event
                        {
                            if let Some(window) = app_handle.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                        }
                        let _ = tray;
                    }
                });

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }

            let _tray = tray_builder.build(app)?;

            // 窗口关闭时最小化到托盘
            if let Some(window) = app.get_webview_window("main") {
                // The Windows launcher loads this crate from poem_gui.dll and
                // WebView2 does not consistently route Ctrl+Shift+I through
                // the host window. Open DevTools explicitly for debug builds
                // so GUI diagnostics remain available regardless of focus.
                #[cfg(debug_assertions)]
                {
                    // WebView2 may not be initialized yet during `setup`.
                    // Retry after the native window has entered its message
                    // loop; calling too early is silently ignored on Windows.
                    let devtools_app = app.handle().clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(800));
                        if let Some(window) = devtools_app.get_webview_window("main") {
                            window.open_devtools();
                            eprintln!("[gui-debug] WebView2 DevTools requested");
                        } else {
                            eprintln!("[gui-debug] main window unavailable; DevTools not opened");
                        }
                    });
                }
                let window_handle = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        // 关闭按钮的语义是隐藏到托盘，不能依赖 pagehide/visibilitychange
                        // 这类 WebView 生命周期事件完成最后一次保存。
                        flush_pending_gui_drafts(&window_handle.app_handle());
                        if let Err(e) = window_handle.hide() {
                            eprintln!("隐藏窗口失败: {}", e);
                        }
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crate::commands::diagnostics::report_frontend_error,
            environment::get_runtime_environment,
            account::account_status,
            account::account_captcha,
            account::account_login,
            account::account_login_2fa,
            account::account_register,
            account::account_send_email_code,
            account::account_reset_password_email,
            account::account_bind_email,
            account::account_cancel_2fa,
            account::account_profile,
            account::account_cached_profile,
            account::account_update_profile,
            account::account_change_password,
            account::account_show_recovery_code,
            account::account_2fa_setup,
            account::account_2fa_enable,
            account::account_2fa_disable,
            account::account_devices,
            account::account_remove_device,
            account::account_sync_status,
            account::account_sync_models,
            account::account_logout,
            core::init_gui,
            core::process_query,
            core::resume_interrupted_query,
            core::cancel_query,
            core::test_api_connection,
            core::get_query_status,
            core::list_pending_permissions,
            core::submit_permission,
            core::get_app_version,
            core::get_build_date,
            ask_user_question::submit_user_question,
            ask_user_question::cancel_user_question,
            core::load_mcp_status,
            core::save_working_directory,
            core::select_working_directory,
            core::create_panel_window,
            core::reattach_session_to_main,
            core::list_windows,
            core::detach_session_from_panel,
            attachment::read_text_attachment,
            attachment::clipboard_file_paths,
            attachment::store_binary_attachment,
            crate::commands::screenshots::read_plugin_screenshot,
            clipboard::read_clipboard_text,
            crate::commands::file_actions::open_changed_file,
            crate::commands::file_actions::read_workspace_file,
            crate::commands::file_actions::save_workspace_file,
            crate::commands::file_actions::open_web_link,
            crate::commands::config::reasoning_effort_levels,
            clipboard::write_clipboard_text,
            config::init,
            config::list_api_profiles,
            config::save_api_profile,
            config::delete_api_profile,
            config::activate_api_profile,
            config::set_api_profile_enabled,
            config::get_runtime_projection,
            config::get_settings_config,
            config::patch_settings,
            config::migrate_cache_directory,
            config::get_storage_status,
            config::change_storage_directory,
            config::has_workspace_config,
            config::list_model_catalog,
            config::list_skills,
            config::toggle_skill,
            config::list_plugins,
            crate::commands::plugin_host::describe_plugin_host,
            crate::commands::plugin_host::set_plugin_host_grants,
            crate::commands::plugin_host::plugin_host_request,
            crate::commands::plugin_host::chat_workspace::load_plugin_chat_workspace,
            crate::commands::plugin_host::workspace::load_plugin_workspace_actions,
            crate::commands::plugin_host::load_plugin_saved_pages,
            crate::commands::plugin_host::manage_extension_component,
            crate::commands::plugin_host::load_plugin_page,
            crate::commands::plugin_host::select_plugin_source,
            crate::commands::plugin_host::install_extension_component,
            crate::commands::plugin_host::load_extension_skill,
            crate::commands::plugin_icons::set_plugin_icon,
            crate::commands::plugin_resources::inspect_plugin_resource_usage,
            crate::commands::plugin_page_assets::load_plugin_page_bundle,
            crate::commands::plugin_embed::plugin_embed_open,
            crate::commands::plugin_embed::plugin_embed_resize,
            crate::commands::plugin_embed::plugin_embed_hide,
            crate::commands::plugin_embed::plugin_embed_close,
            crate::commands::plugin_host::policy::reset_plugin_host_permissions,
            crate::commands::plugin_host::policy::list_plugin_permission_audit,
            crate::commands::plugin_host::policy::list_plugin_host_permission_requests,
            crate::commands::plugin_host::policy::set_plugin_host_rules,
            crate::commands::plugin_host::policy::respond_plugin_host_permission,
            crate::commands::plugin_catalog::list_plugin_catalog,
            crate::commands::helunox::plugin_slot_request,
            crate::commands::plugin_chat_events::get_plugin_chat_mode,
            crate::commands::plugin_chat_events::set_plugin_chat_mode,
            crate::commands::helunox::plugin_slot_status,
            crate::commands::plugin_catalog::set_plugin_enabled,
            config::toggle_plugin,
            config::manage_plugin,
            config::list_mcp_servers,
            config::toggle_mcp_server,
            plugin_marketplace::get_plugin_marketplace_config,
            plugin_marketplace::list_marketplace_plugins,
            plugin_marketplace::get_marketplace_plugin,
            plugin_marketplace::list_marketplace_plugin_versions,
            plugin_marketplace::list_marketplace_plugin_ratings,
            plugin_marketplace::list_marketplace_plugin_comments,
            plugin_marketplace::create_marketplace_comment,
            plugin_marketplace::submit_marketplace_rating,
            plugin_marketplace::like_marketplace_comment,
            plugin_marketplace::report_marketplace_comment,
            plugin_marketplace::install_marketplace_plugin,
            permissions_config::get_permission_preset,
            permissions_config::set_permission_preset,
            permissions_config::set_session_permission_preset,
            permissions_config::get_global_permission_preset,
            permissions_config::export_permission_presets,
            permissions_config::import_permission_presets,
            permissions_config::list_global_permission_rules,
            permissions_config::list_project_permission_rules,
            permissions_config::list_terminal_rule_projects,
            permissions_config::migrate_legacy_terminal_rules_to_current_project,
            permissions_config::trust_project,
            permissions_config::untrust_project,
            permissions_config::validate_project_path,
            permissions_config::list_project_terminal_rules,
            permissions_config::save_project_terminal_rules,
            permissions_config::save_global_permission_rules,
            permissions_config::get_session_permission_state,
            permissions_config::list_permission_presets,
            permissions_config::save_permission_presets,
            permissions_config::list_available_permission_tools,
            config::list_agent_configs,
            config::get_usage_stats,
            config::update_usage_stats,
            config::get_daily_stats,
            config::get_recent_daily_stats,
            sandbox_config::get_security_settings,
            sandbox_config::save_security_settings,
            sandbox_config::get_sandbox_settings,
            sandbox_config::reset_sandbox_settings,
            session::create_session,
            session::list_sessions,
            session::get_chat_history_stats,
            session::delete_session,
            session::switch_session,
            session::begin_session_selection,
            session::clear_session_selection,
            session::import_poemai_session,
            session::import_session_bundle,
            session::get_current_session,
            session::flush_session,
            session::update_session_title,
            session::set_session_working_directory,
            session::get_session_messages,
            session::get_session_messages_by_id,
            session::export_current_session,
            session::get_session_deep_link,
            session::fork_chat_session,
            session::clear_session_messages,
            session::truncate_session_before_message,
            session::search_messages,
            slash_command::execute_gui_slash_command,
            slash_command::list_gui_slash_commands,
            slash_command::plan_gui_session_rollback,
            slash_command::rewind_gui_session,
            message::add_message,
            message::upsert_dispatch_messages,
            message::get_messages,
            message::clear_messages,
            message::update_message_status,
            memory::list_memories,
            memory::list_memory_events,
            crate::memos_services::get_memos_local_services_status,
            memory::put_memory,
            memory::delete_memory,
            memory::export_memories,
            memory::import_memories,
            memory::migrate_memory_records,
            memory::rebuild_memory_index,
            memory::get_dream_status,
            agent::list_agents,
            agent::get_agent,
            agent::build_generate_agent_request,
            agent::validate_agent_draft,
            agent::save_created_agent,
            agent::save_agent_override,
            agent::delete_agent_definition,
            agent::list_agent_status,
            agent::get_active_agents,
            agent::get_active_child_agents_for_session,
            agent::list_child_agents_for_session,
            agent::get_subagent_live_events,
            agent::get_all_agent_status,
            agent::get_agent_detail,
            agent::get_agent_snapshot,
            agent::launch_agent_worker,
            agent::continue_agent_worker,
            agent::stop_agent_worker,
            task::list_tasks,
            task::get_session_work_graph,
            task::get_agent_events,
            task::get_agent_mailboxes,
            task::get_subagent_transcript,
            task::create_task,
            task::update_task,
            task::delete_task,
            task::clear_tasks,
            prompts::list_prompt_templates,
            prompts::save_prompt_template,
            prompts::delete_prompt_template,
            prompts::export_prompt_templates,
            prompts::import_prompt_templates,
            cache::inspect_poemai_cache,
            cache::list_quarantined_sessions,
            cache::restore_quarantined_session,
            mcp_runtime::refresh_mcp_connections,
            mcp_runtime::mcp_management_snapshot,
            mcp_runtime::mcp_runtime_snapshot,
            mcp_runtime::connect_mcp_server,
            mcp_runtime::disconnect_mcp_server,
            mcp_runtime::reconnect_mcp_server,
            mcp_runtime::grant_mcp_consent,
            mcp_runtime::revoke_mcp_consent,
            mcp_runtime::approve_project_mcp_server,
            ide_diff::get_ide_diff_status,
            ide_diff::open_ide_diff,
            ide_diff::close_ide_diff_tab,
            i18n::gui_set_locale,
            crate::commands::plugin_catalog::apply_plugin_plan,
            plugin_marketplace::cancel_marketplace_install,
            plugin_marketplace::sync_marketplace_revocations,
            task::claim_legacy_subagent_history,
            mcp_runtime::inspect_mcp_supervisor,
            mcp_runtime::maintain_mcp_supervisor,
            agent::interrupt_agent_worker,
            agent::resume_agent_worker,
            crate::commands::plugin_host::workspace::inspect_plugin_contributions,
            crate::commands::plugin_host::workspace::clear_plugin_contributions,
            crate::commands::plugin_host::execution_diagnostics::list_plugin_execution_diagnostics,
            crate::commands::plugin_host::execution_diagnostics::clear_plugin_execution_diagnostics,
            crate::commands::plugin_host::execution_diagnostics::reset_all_plugin_execution_diagnostics,
            i18n::gui_load_locale,
            crate::commands::plugin_catalog::inspect_plugin_recovery,
            crate::commands::plugin_catalog::recover_plugin_transactions,
            crate::commands::plugin_catalog::preview_plugin_legacy_repair,
            crate::commands::plugin_catalog::apply_plugin_legacy_repair,
            crate::commands::plugin_source_policy::inspect_plugin_source_policy,
            crate::commands::plugin_source_policy::save_plugin_source_policy,
        ])
        .build(tauri::generate_context!())
        .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)
}
