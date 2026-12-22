/// 使用系统原生弹窗获取明文文本输入（macOS 使用进程内 NSAlert 瞬时弹出，Windows 使用无黑框 WinForms）。
/// 返回 `None` 表示取消或输入为空，`Some(text)` 表示非空输入。
pub fn prompt_input(title: &str, message: &str, default_value: &str) -> Option<String> {
    platform_prompt_input(title, message, default_value).flatten()
}

/// 允许提交空字符串以清除可选字段（如备注名或独立服务地址）。
/// 返回 `None` 表示用户取消，`Some(None)` 表示清空，`Some(Some(val))` 表示新值。
pub fn prompt_input_allow_empty(
    title: &str,
    message: &str,
    default_value: &str,
) -> Option<Option<String>> {
    platform_prompt_input(title, message, default_value)
}

/// 弹出原生确认框，默认选中“取消”，防止误删 Key。
pub fn confirm(title: &str, message: &str) -> bool {
    platform_confirm(title, message)
}

/// macOS 菜单栏应用（Accessory 模式）默认无主菜单，补齐最小 Edit 菜单以确保输入框支持 Cmd+C/V/X/A。
#[cfg(target_os = "macos")]
pub fn install_macos_edit_menu() {
    use objc2::sel;
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::{MainThreadMarker, NSString};

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.mainMenu().is_some() {
        return;
    }

    let main_menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str(""));
    let edit_holder = NSMenuItem::new(mtm);
    let edit_menu = NSMenu::initWithTitle(mtm.alloc::<NSMenu>(), &NSString::from_str("Edit"));

    let entries = [
        ("撤销", sel!(undo:), "z"),
        ("剪切", sel!(cut:), "x"),
        ("拷贝", sel!(copy:), "c"),
        ("粘贴", sel!(paste:), "v"),
        ("全选", sel!(selectAll:), "a"),
    ];
    for (title, action, key) in entries {
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc::<NSMenuItem>(),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        };
        edit_menu.addItem(&item);
    }

    main_menu.setSubmenu_forItem(Some(&edit_menu), &edit_holder);
    main_menu.addItem(&edit_holder);
    app.setMainMenu(Some(&main_menu));
}

#[cfg(not(target_os = "macos"))]
pub fn install_macos_edit_menu() {}

#[cfg(target_os = "macos")]
fn platform_prompt_input(
    title: &str,
    message: &str,
    default_value: &str,
) -> Option<Option<String>> {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication, NSTextField};
    use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString};

    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    alert.addButtonWithTitle(&NSString::from_str("确定"));
    alert.addButtonWithTitle(&NSString::from_str("取消"));

    let field = NSTextField::textFieldWithString(&NSString::from_str(default_value), mtm);
    field.setFrame(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(340.0, 24.0),
    ));
    field.setEditable(true);
    field.setSelectable(true);
    field.setBezeled(true);
    alert.setAccessoryView(Some(&field));

    alert.layout();
    let window = alert.window();
    window.setInitialFirstResponder(Some(&field));
    let _ = window.makeFirstResponder(Some(&field));
    unsafe {
        field.selectText(None);
    }

    if alert.runModal() != NSAlertFirstButtonReturn {
        return None;
    }

    let val = field.stringValue().to_string().trim().to_string();
    if val.is_empty() {
        Some(None)
    } else {
        Some(Some(val))
    }
}

#[cfg(target_os = "macos")]
fn platform_confirm(title: &str, message: &str) -> bool {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication};
    use objc2_foundation::{MainThreadMarker, NSString};

    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    // 默认高亮“取消”防止误删（Esc 取消，需显式点击“确定”）
    let cancel_btn = alert.addButtonWithTitle(&NSString::from_str("取消"));
    let ok_btn = alert.addButtonWithTitle(&NSString::from_str("删除"));
    cancel_btn.setKeyEquivalent(&NSString::from_str("\r"));
    ok_btn.setKeyEquivalent(&NSString::from_str(""));

    alert.runModal() != NSAlertFirstButtonReturn
}

#[cfg(target_os = "windows")]
fn platform_prompt_input(
    title: &str,
    message: &str,
    default_value: &str,
) -> Option<Option<String>> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let esc = |s: &str| s.replace('\'', "''").replace(['\r', '\n'], " ");

    let ps = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = New-Object System.Windows.Forms.Form
$form.Text = '{title}'
$form.Size = New-Object System.Drawing.Size(460,170)
$form.FormBorderStyle = 'FixedDialog'
$form.MaximizeBox = $false
$form.MinimizeBox = $false
$form.StartPosition = 'CenterScreen'
$form.TopMost = $true
$label = New-Object System.Windows.Forms.Label
$label.Location = New-Object System.Drawing.Point(14,14)
$label.Size = New-Object System.Drawing.Size(420,30)
$label.Text = '{message}'
$form.Controls.Add($label)
$textBox = New-Object System.Windows.Forms.TextBox
$textBox.Location = New-Object System.Drawing.Point(14,50)
$textBox.Size = New-Object System.Drawing.Size(416,24)
$textBox.Text = '{default}'
$form.Controls.Add($textBox)
$ok = New-Object System.Windows.Forms.Button
$ok.Location = New-Object System.Drawing.Point(264,88)
$ok.Size = New-Object System.Drawing.Size(80,28)
$ok.Text = '确定'
$ok.DialogResult = [System.Windows.Forms.DialogResult]::OK
$form.AcceptButton = $ok
$form.Controls.Add($ok)
$cancel = New-Object System.Windows.Forms.Button
$cancel.Location = New-Object System.Drawing.Point(350,88)
$cancel.Size = New-Object System.Drawing.Size(80,28)
$cancel.Text = '取消'
$cancel.DialogResult = [System.Windows.Forms.DialogResult]::Cancel
$form.CancelButton = $cancel
$form.Controls.Add($cancel)
$form.Add_Shown({{ $form.Activate(); $textBox.Focus(); $textBox.SelectAll() }})
if ($form.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    Write-Output $textBox.Text
}} else {{
    exit 1
}}
"#,
        title = esc(title),
        message = esc(message),
        default = esc(default_value),
    );

    let encoded = encode_powershell_utf16le_base64(&ps);
    let output = Command::new("powershell")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-EncodedCommand",
            &encoded,
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if val.is_empty() {
        Some(None)
    } else {
        Some(Some(val))
    }
}

#[cfg(target_os = "windows")]
fn platform_confirm(title: &str, message: &str) -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let esc = |s: &str| s.replace('\'', "''").replace(['\r', '\n'], " ");
    let ps = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
$res = [System.Windows.Forms.MessageBox]::Show('{message}', '{title}', [System.Windows.Forms.MessageBoxButtons]::YesNo, [System.Windows.Forms.MessageBoxIcon]::Warning, [System.Windows.Forms.MessageBoxDefaultButton]::Button2)
if ($res -eq [System.Windows.Forms.DialogResult]::Yes) {{ exit 0 }} else {{ exit 1 }}
"#,
        title = esc(title),
        message = esc(message)
    );
    let encoded = encode_powershell_utf16le_base64(&ps);
    Command::new("powershell")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-EncodedCommand",
            &encoded,
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(any(target_os = "windows", test))]
fn encode_powershell_utf16le_base64(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    base64_encode(&bytes)
}

#[cfg(any(target_os = "windows", test))]
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_prompt_input(
    _title: &str,
    _message: &str,
    _default_value: &str,
) -> Option<Option<String>> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_confirm(_title: &str, _message: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf16le_base64_for_powershell() {
        // "hi" in UTF-16LE is [0x68, 0x00, 0x69, 0x00] -> "aABpAA=="
        assert_eq!(encode_powershell_utf16le_base64("hi"), "aABpAA==");
    }
}
