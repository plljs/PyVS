use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeEnvironmentInfo {
    pub id: String,
    pub label: String,
    pub configured_path: Option<String>,
    pub selected_path: Option<String>,
    pub candidates: Vec<String>,
    pub search_order: Vec<String>,
    pub available: bool,
}

#[tauri::command]
pub fn get_runtime_environment(
    state: tauri::State<'_, crate::GuiState>,
) -> Result<Vec<RuntimeEnvironmentInfo>, String> {
    let config = super::config::active_config(&state)?;
    Ok(
        poem_cli::runtime::local_runtime_environment_report(Some(&config.runtime_preferences))
            .into_iter()
            .map(|item| RuntimeEnvironmentInfo {
                id: item.id,
                label: item.label,
                configured_path: item.configured_path,
                selected_path: item.selected_path,
                candidates: item.candidates,
                search_order: item.search_order,
                available: item.available,
            })
            .collect(),
    )
}
