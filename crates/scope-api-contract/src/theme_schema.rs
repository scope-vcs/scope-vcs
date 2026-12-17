use serde_json::{Map, Value, json};

pub const THEME_SCHEMA: &str = include_str!("themes.json");
pub const MAX_THEME_BYTES: usize = 16 * 1024;

pub fn validate_theme(source: &str) -> Result<(), String> {
    resolve_theme(None, Some(source), None).map(|_| ())
}

pub fn validate_account_theme(source: &str) -> Result<(), String> {
    resolve_theme(Some(source), None, None).map(|_| ())
}

pub fn resolve_theme(
    account: Option<&str>,
    repository: Option<&str>,
    personal: Option<&str>,
) -> Result<Value, String> {
    let catalogue: Value = serde_json::from_str(THEME_SCHEMA).map_err(|e| e.to_string())?;
    let mut theme = json!({});
    apply(
        &mut theme,
        &catalogue["presets"]["scope"],
        &catalogue,
        "scope",
    )?;
    for (layer, source) in [
        ("account", account),
        ("repository", repository),
        ("personal", personal),
    ] {
        let Some(source) = source else { continue };
        if layer == "repository" && theme["repositoryThemes"] == false {
            continue;
        }
        if source.len() > MAX_THEME_BYTES {
            return Err("Theme exceeds 16 KiB".into());
        }
        let input =
            serde_json::from_str(source).map_err(|e| format!("Invalid {layer} theme JSON: {e}"))?;
        apply(&mut theme, &input, &catalogue, layer)?;
    }

    check_contrast(&theme["colors"], "colors", &catalogue["statusContrast"])?;
    if let Some(surfaces) = theme["surfaces"].as_object() {
        for (page, style) in surfaces {
            if let Some(overrides) = style.get("colors") {
                let mut colors = theme["colors"].clone();
                merge(&mut colors, overrides);
                check_contrast(
                    &colors,
                    &format!("surfaces.{page}.colors"),
                    &catalogue["statusContrast"],
                )?;
            }
        }
    }
    Ok(theme)
}

fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, String> {
    value
        .as_object()
        .ok_or_else(|| format!("{path} must be an object"))
}

fn merge(target: &mut Value, patch: &Value) {
    if let (Some(current), Some(fields)) = (target.as_object_mut(), patch.as_object()) {
        for (key, value) in fields {
            merge(current.entry(key).or_insert(Value::Null), value);
        }
    } else {
        *target = patch.clone();
    }
}

fn apply(target: &mut Value, input: &Value, catalogue: &Value, layer: &str) -> Result<(), String> {
    let fields = object(input, layer)?;
    let surface = layer.starts_with("surfaces.");
    if let Some(preset) = fields.get("extends") {
        if surface {
            return Err(format!("{layer} cannot extend a preset"));
        }
        let defaults = preset
            .as_str()
            .and_then(|key| catalogue["presets"].get(key))
            .ok_or("Unknown theme preset")?;
        apply(target, defaults, catalogue, "preset")?;
    }
    if let Some(palette) = fields.get("palette") {
        let colors = palette
            .as_str()
            .and_then(|key| catalogue["palettes"].get(key))
            .ok_or("Unknown theme palette")?;
        merge(&mut target["colors"], colors);
    }
    for (key, value) in fields {
        let path = format!("{layer}.{key}");
        match key.as_str() {
            "extends" | "palette" => continue,
            "name" if !surface => {
                if !value.as_str().is_some_and(|s| {
                    !s.trim().is_empty() && s.chars().count() <= 80 && !s.contains(char::is_control)
                }) {
                    return Err(
                        "Theme name must be 1–80 characters without control characters".into(),
                    );
                }
            }
            "repositoryThemes" if layer == "account" && value.is_boolean() => {}
            "repositoryThemes" => {
                return Err("repositoryThemes must be a boolean on the account theme only".into());
            }
            "surfaces" if !surface => {
                for (page, style) in object(value, &path)? {
                    if !matches!(page.as_str(), "home" | "request" | "code" | "diff") {
                        return Err(format!("Unknown theme surface {page}"));
                    }
                    let overrides = &mut target["surfaces"][page];
                    if overrides.is_null() {
                        *overrides = json!({});
                    }
                    apply(overrides, style, catalogue, &format!("surfaces.{page}"))?;
                }
                continue;
            }
            "colors" => {
                for (mode, colors) in object(value, &path)? {
                    if !matches!(mode.as_str(), "light" | "dark") {
                        return Err(format!("Unknown color mode {mode}"));
                    }
                    for (token, color) in object(colors, &format!("{path}.{mode}"))? {
                        if catalogue["palettes"]["scope"][mode].get(token).is_none() {
                            return Err(format!("Unknown color {path}.{mode}.{token}"));
                        }
                        if rgb(color).is_none() {
                            return Err(format!("{path}.{mode}.{token} must be #RRGGBB"));
                        }
                    }
                }
            }
            "geometry" | "typography" => {
                for (field, setting) in object(value, &path)? {
                    let valid = match (key.as_str(), field.as_str()) {
                        ("geometry", "radius") => setting.as_f64().is_some_and(|radius| {
                            (0.0..=16.0).contains(&radius) && radius.fract() == 0.0
                        }),
                        ("geometry", "shadows") => setting.is_boolean(),
                        ("typography", "weight") => {
                            matches!(setting.as_f64(), Some(400.0 | 500.0 | 600.0 | 700.0))
                        }
                        ("typography", "heading" | "body" | "mono") => {
                            option(catalogue, field, setting)
                        }
                        _ => return Err(format!("Unknown theme field {path}.{field}")),
                    };
                    if !valid {
                        return Err(format!("Invalid value for {path}.{field}"));
                    }
                }
            }
            "density" | "syntax" | "motion" => {
                if !option(catalogue, key, value) {
                    return Err(format!("Invalid value for {path}"));
                }
            }
            _ => return Err(format!("Unknown theme field {path}")),
        }
        merge(&mut target[key], value);
    }
    Ok(())
}

fn option(catalogue: &Value, key: &str, value: &Value) -> bool {
    catalogue["options"][key]
        .as_array()
        .is_some_and(|choices| choices.contains(value))
}

fn rgb(color: &Value) -> Option<u32> {
    let hex = color.as_str()?.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

fn luminance(color: &Value) -> Result<f64, String> {
    let color = rgb(color).ok_or("Invalid palette color")?;
    let channel = |shift: u32| {
        let c = f64::from((color >> shift) & 255) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Ok(0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0))
}

fn check_contrast(colors: &Value, path: &str, status: &Value) -> Result<(), String> {
    for mode in ["light", "dark"] {
        for background in ["background", "surface"] {
            let bg = luminance(&colors[mode][background])?;
            let native = luminance(&status[mode])?;
            let ratio = if mode == "light" {
                (bg + 0.05) / (native + 0.05)
            } else {
                (native + 0.05) / (bg + 0.05)
            };
            if ratio < 4.5 {
                return Err(format!(
                    "{path}.{mode}.{background} needs at least 4.5:1 contrast against status text"
                ));
            }
            for ink in ["foreground", "accent", "muted"] {
                let fg = luminance(&colors[mode][ink])?;
                if (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05) < 4.5 {
                    return Err(format!(
                        "{path}.{mode}.{ink} needs at least 4.5:1 contrast against {background}"
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_presets_and_palettes_replace_only_the_fields_they_supply() -> Result<(), String> {
        let theme = resolve_theme(
            Some(
                r##"{
                "typography":{"mono":"System","heading":"Inter"},
                "colors":{"dark":{"accent":"#ffffff"}},
                "surfaces":{"code":{"density":"compact","geometry":{"radius":0}}}
            }"##,
            ),
            Some(
                r##"{
                "colors":{"light":{"accent":"#99410b"}},
                "palette":"slate","extends":"paper",
                "surfaces":{"code":{"palette":"nord","geometry":{"shadows":true}}}
            }"##,
            ),
            Some(
                r#"{"typography":{"heading":"System"},"surfaces":{"code":{"density":"spacious"}}}"#,
            ),
        )?;
        let slate = resolve_theme(None, None, Some(r#"{"palette":"slate"}"#))?;
        let nord = resolve_theme(None, None, Some(r#"{"extends":"nord"}"#))?;
        assert_eq!(theme["colors"]["dark"], slate["colors"]["dark"]);
        assert_eq!(theme["colors"]["light"]["accent"], "#99410b");
        assert_eq!(
            theme["typography"],
            json!({"mono":"System","body":"Georgia","heading":"System","weight":500})
        );
        assert_eq!(
            theme["surfaces"]["code"],
            json!({
                "density":"spacious","geometry":{"radius":0,"shadows":true},"colors":nord["colors"]
            })
        );
        Ok(())
    }

    #[test]
    fn repository_opt_out_is_account_only_and_keeps_personal_overrides() -> Result<(), String> {
        let account = r#"{"repositoryThemes":false,"motion":"reduced"}"#;
        assert!(validate_theme(account).is_err());
        assert!(
            validate_account_theme(r#"{"surfaces":{"home":{"repositoryThemes":true}}}"#).is_err()
        );
        let theme = resolve_theme(
            Some(account),
            Some(r#"{"motion":"system","density":"compact"}"#),
            Some(r#"{"density":"spacious"}"#),
        )?;
        assert_eq!(theme["motion"], "reduced");
        assert_eq!(theme["density"], "spacious");
        Ok(())
    }

    #[test]
    fn a_reversed_palette_cannot_hide_native_status_text() {
        let hidden = r##"{"colors":{"dark":{"background":"#ffffff","surface":"#f5f5f5","foreground":"#111111","muted":"#555555","accent":"#0b5c46"}}}"##;
        assert!(matches!(validate_theme(hidden), Err(reason) if reason.contains("status text")));
    }

    #[test]
    fn independently_readable_overrides_can_clash_on_a_page_after_composition() -> Result<(), String>
    {
        let account = r##"{"surfaces":{"diff":{"colors":{"dark":{"accent":"#999999"}}}}}"##;
        let repository = r#"{"extends":"nord"}"#;
        validate_account_theme(account)?;
        validate_theme(repository)?;
        let result = resolve_theme(Some(account), Some(repository), None);
        assert!(matches!(result, Err(error) if error.contains("surfaces.diff.colors.dark.accent")));
        Ok(())
    }
}
