# Adding a Language to RustMix

RustMix uses a lightweight, zero-dependency localization helper (`AppLanguage`) inside `apps/rustmix-winui/src/main.rs`. It automatically follows the user's Windows display language (`GetUserDefaultUILanguage()`) when set to **System**, and lets users override it anytime under **Settings → General → Language**.

Currently supported languages:
- **English (`en`)** — default fallback
- **Spanish (`es`)** — auto-detected when Windows primary `LANGID` is `0x0A`

## Step-by-Step: Adding a New Language (e.g., French `fr`)

1. **Add a variant to `AppLanguage`** in `apps/rustmix-winui/src/main.rs`:
   ```rust
   #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "lowercase")]
   enum AppLanguage {
       #[default]
       System,
       English,
       Spanish,
       French, // <-- new
   }
   ```

2. **Add auto-detection in `AppLanguage::resolve()`** using the Windows primary language ID (`LANGID`):
   ```rust
   let lang_id = unsafe { GetUserDefaultUILanguage() } & 0x03FF;
   match lang_id {
       0x0A => return Self::Spanish,
       0x0C => return Self::French, // LANG_FRENCH
       _ => {}
   }
   ```
   Common primary IDs: `0x07` German, `0x0C` French, `0x10` Italian, `0x16` Portuguese, `0x11` Japanese, `0x04` Chinese.

3. **Extend `AppLanguage::tr(...)` (or add a dedicated string table):**
   - Pass the translated string for the new variant.
   - Keep strings concise so they fit cleanly in sidebar rows, dropdowns, and mixer column headers at the minimum window size (`1120 × 680`).

4. **Expose it in the Settings dropdown** (`build_settings_page`):
   - Append the display name (in its native language, e.g., `"Français"`) to the Language `ComboBox` `items_source` and match its index in `on_selection_changed`.

## Verification Checklist
- Run `cargo test -p rustmix-winui --bin rustmix-winui` and `cargo build -p rustmix-winui --release`.
- Open **Settings → General → Language**, select your new language, and verify:
  - Sidebar labels (`Mixer`, `Game`, `Chat`, `Media`, `Aux`, `Mic`, `Guide`, `Settings`)
  - Mixer headers, `Device`, `Mute` / `Muted`, `Refresh`, and `Assigned apps`
  - All 6 steps of the interactive tutorial overlay
  - Settings categories, dropdowns, and `What's new` changelog page
- Confirm no text clips or wraps awkwardly at `1120 × 680` and `1440 × 765`.
