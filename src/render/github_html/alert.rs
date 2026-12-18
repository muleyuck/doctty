use std::fmt;

use comrak::{
    nodes::{AlertType, NodeAlert},
    options::AlertStyleType,
};

/// Writes the opening of an alert with the octicon github.com puts before its title.
pub(super) fn write_alert_start(output: &mut dyn fmt::Write, alert: &NodeAlert) -> fmt::Result {
    let class = alert.alert_type.css_class(AlertStyleType::Specific);
    write!(
        output,
        r#"<div class="markdown-alert {class}">
<p class="markdown-alert-title">{}"#,
        icon(alert.alert_type)
    )?;
    match &alert.title {
        Some(title) => comrak::html::escape(output, title)?,
        None => output.write_str(alert.alert_type.default_title())?,
    }
    output.write_str("</p>\n")
}

fn icon(alert_type: AlertType) -> &'static str {
    match alert_type {
        AlertType::Note => {
            r#"<svg class="octicon octicon-info mr-2" viewBox="0 0 16 16" version="1.1" width="16" height="16" aria-hidden="true"><path d="M0 8a8 8 0 1 1 16 0A8 8 0 0 1 0 8Zm8-6.5a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM6.5 7.75A.75.75 0 0 1 7.25 7h1a.75.75 0 0 1 .75.75v2.75h.25a.75.75 0 0 1 0 1.5h-2a.75.75 0 0 1 0-1.5h.25v-2h-.25a.75.75 0 0 1-.75-.75ZM8 6a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"></path></svg>"#
        }
        AlertType::Tip => {
            r#"<svg class="octicon octicon-light-bulb mr-2" viewBox="0 0 16 16" version="1.1" width="16" height="16" aria-hidden="true"><path d="M8 1.5a4.75 4.75 0 0 0-2.633 8.703c.603.398.883.91.883 1.547V12h3.5v-.25c0-.638.28-1.15.883-1.547A4.75 4.75 0 0 0 8 1.5ZM5.75 13.25a.75.75 0 0 1 .75-.75h3a.75.75 0 0 1 0 1.5h-3a.75.75 0 0 1-.75-.75ZM6.5 15a.75.75 0 0 1 0-1.5h2a.75.75 0 0 1 0 1.5h-2Z"></path></svg>"#
        }
        AlertType::Important => {
            r#"<svg class="octicon octicon-report mr-2" viewBox="0 0 16 16" version="1.1" width="16" height="16" aria-hidden="true"><path d="M1.75 2A1.75 1.75 0 0 0 0 3.75v8.5C0 13.216.784 14 1.75 14h12.5A1.75 1.75 0 0 0 16 12.25v-8.5A1.75 1.75 0 0 0 14.25 2H1.75ZM8 4.75a.75.75 0 0 1 .75.75v3.25a.75.75 0 0 1-1.5 0V5.5A.75.75 0 0 1 8 4.75Zm0 6a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"></path></svg>"#
        }
        AlertType::Warning => {
            r#"<svg class="octicon octicon-alert mr-2" viewBox="0 0 16 16" version="1.1" width="16" height="16" aria-hidden="true"><path d="M6.457 1.047c.659-1.17 2.427-1.17 3.086 0l5.482 9.737c.648 1.152-.185 2.591-1.543 2.591H2.518c-1.358 0-2.191-1.439-1.543-2.59L6.457 1.047ZM8 5.25a.75.75 0 0 0-.75.75v2.25a.75.75 0 0 0 1.5 0V6A.75.75 0 0 0 8 5.25Zm0 5.25a1 1 0 1 0 0-2 1 1 0 0 0 0 2Z"></path></svg>"#
        }
        AlertType::Caution => {
            r#"<svg class="octicon octicon-stop mr-2" viewBox="0 0 16 16" version="1.1" width="16" height="16" aria-hidden="true"><path d="M4.47.22A.749.749 0 0 1 5 0h6c.2 0 .39.08.53.22l4.25 4.25c.14.14.22.33.22.53v6a.749.749 0 0 1-.22.53l-4.25 4.25a.749.749 0 0 1-.53.22H5a.749.749 0 0 1-.53-.22L.22 11.53A.749.749 0 0 1 0 11V5c0-.2.08-.39.22-.53L4.47.22Zm.84 1.28L1.5 5.31v5.38l3.81 3.81h5.38l3.81-3.81V5.31L10.69 1.5H5.31ZM8 4c.535 0 .954.462.9.995l-.35 3.507a.552.552 0 0 1-1.1 0l-.35-3.507A.905.905 0 0 1 8 4Zm.002 7a1 1 0 1 1 0-2 1 1 0 0 1 0 2Z"></path></svg>"#
        }
    }
}
