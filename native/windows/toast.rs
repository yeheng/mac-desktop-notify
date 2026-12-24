use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::*,
    core::{HSTRING, Result},
};
use windows_registry::CURRENT_USER;

const APP: &str = "Yeheng.MacDesktopNotify";
pub(super) fn register() -> Result<ToastNotifier> {
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_thread())?;
    let key = CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{APP}"))?;
    key.set_string("DisplayName", "桌面通知中心")?;
    key.set_string("CustomActivator", "{AF099312-4F8A-4B25-8CDF-7B7E439450D9}")?;
    // A fixed command keeps untrusted protocol parameters out of the command line.
    let scheme = CURRENT_USER.create(r"Software\Classes\mdn-desktop")?;
    scheme.set_string("", "URL:Desktop Notify")?;
    scheme.set_string("URL Protocol", "")?;
    scheme
        .create(r"shell\open\command")?
        .set_string("", format!(r#""{}" --history"#, exe.display()))?;
    ToastNotificationManager::CreateToastNotifierWithId(&APP.into())
}

fn key(s: &str) -> HSTRING {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    format!("{:016x}", h.finish()).into()
}

#[derive(PartialEq)]
struct Entry {
    title: String,
    body: String,
    status: String,
    progress: Option<f64>,
    tag: HSTRING,
    group: HSTRING,
}
impl Entry {
    fn from(row: &Value) -> Self {
        let text = |field: &str| row[field].as_str().unwrap_or("");
        Self {
            title: text("title").chars().take(160).collect(),
            body: text("body").chars().take(480).collect(),
            status: text("detail").chars().take(120).collect(),
            progress: row["progress"].as_f64().map(|v| v.clamp(0., 1.)),
            tag: if row["replace"] == true {
                "latest".into()
            } else {
                key(text("id"))
            },
            group: key(text("group")),
        }
    }

    fn send(&self, notifier: &ToastNotifier, previous: Option<&Entry>) -> Result<()> {
        let data = NotificationData::new()?;
        let values = data.Values()?;
        for (name, value) in [
            ("heading", &self.title),
            ("message", &self.body),
            ("context", &self.status),
        ] {
            values.Insert(&name.into(), &HSTRING::from(value.as_str()))?;
        }
        if let Some(v) = self.progress {
            values.Insert(&"amount".into(), &HSTRING::from(v.to_string()))?;
        }
        // Updates never recreate a toast the user has dismissed.
        if let Some(p) = previous
            && self.tag == p.tag
            && self.group == p.group
        {
            match notifier.UpdateWithTagAndGroup(&data, &self.tag, &self.group)? {
                NotificationUpdateResult::NotificationNotFound => return Ok(()),
                NotificationUpdateResult::Succeeded
                    if p.progress.is_some() != self.progress.is_some() => {}
                NotificationUpdateResult::Succeeded => return Ok(()),
                _ => {
                    return Err(windows::core::Error::new(
                        windows::core::HRESULT(0x80004005u32 as i32),
                        "Toast update failed",
                    ));
                }
            }
        }
        let line = if self.progress.is_some() {
            r#"<progress value="{amount}" status="{context}"/>"#
        } else {
            r#"<text>{context}</text>"#
        };
        let xml = XmlDocument::new()?;
        let template = format!(
            r#"<toast activationType="protocol" launch="mdn-desktop://history">
            <visual><binding template="ToastGeneric">
                <text>{{heading}}</text><text>{{message}}</text>{line}
            </binding></visual><audio silent="true"/>
        </toast>"#
        );
        xml.LoadXml(&template.into())?;
        let toast = ToastNotification::CreateToastNotification(&xml)?;
        toast.SetTag(&self.tag)?;
        toast.SetGroup(&self.group)?;
        toast.SetData(&data)?;
        toast.SetSuppressPopup(previous.is_some())?;
        notifier.Show(&toast)
    }
}

/// 平台还没为这个 AUMID 建好条目时 `Setting()` 会失败，此时不能断定通知被关闭，
/// 照常发送：Windows 在第一次成功展示后补上应用条目。
fn allowed(notifier: &ToastNotifier) -> bool {
    !matches!(notifier.Setting(), Ok(setting) if setting != NotificationSetting::Enabled)
}

#[derive(Default)]
pub(super) struct Toasts(HashMap<String, Entry>);
impl Toasts {
    pub fn sync(&mut self, notifier: &ToastNotifier, rows: &[Value]) -> Result<()> {
        let active: HashSet<_> = rows.iter().filter_map(|row| row["id"].as_str()).collect();
        self.0.retain(|id, _| active.contains(id.as_str()));
        if rows.is_empty() || !allowed(notifier) {
            return Ok(());
        }
        for row in rows.iter().rev() {
            let Some(id) = row["id"].as_str() else {
                continue;
            };
            let entry = Entry::from(row);
            let old = self.0.get(id);
            if old == Some(&entry) {
                continue;
            }
            if let Some(p) = old
                && (entry.tag != p.tag || entry.group != p.group)
            {
                ToastNotificationManager::History()?.RemoveGroupedTagWithId(
                    &p.tag,
                    &p.group,
                    &APP.into(),
                )?;
            }
            entry.send(notifier, old)?;
            self.0.insert(id.to_owned(), entry);
        }
        Ok(())
    }
    pub fn mirror(notifier: &ToastNotifier, title: String, body: String) -> Result<()> {
        if allowed(notifier) {
            Entry::from(&serde_json::json!({"id":uuid::Uuid::new_v4(),"title":title,"body":body}))
                .send(notifier, None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn tags_separate_tasks_and_coalesce_replaceable_messages() {
        let row = |id: &str, group: &str, replace: bool| {
            Entry::from(&json!({"id":id,"group":group,"replace":replace,"progress":0.5}))
        };
        let a = row("1", "CI", false);
        let b = row("2", "CI", false);
        assert_ne!(a.tag, b.tag);
        assert_eq!(a.group, b.group);
        assert_eq!(a.progress, Some(0.5));
        assert_eq!(row("1", "CI", true).tag, row("2", "CI", true).tag);
        assert_ne!(row("1", "CI", true).group, row("1", "other", true).group);
        assert_eq!(a.tag.len(), 16);
    }
}
