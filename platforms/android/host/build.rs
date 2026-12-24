use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=KAIRUX_ANDROID_APP_RS");
    let source = match env::var("KAIRUX_ANDROID_APP_RS") {
        Ok(app) => {
            println!("cargo:rerun-if-changed={app}");
            let code = fs::read_to_string(&app).expect("read app.rs");
            let module = format!("#[path = {app:?}]\nmod project_app;\n");
            if declares_only_app_function(&code) {
                module
                    + "type HostApp = any_app::AnyApp;\n"
                    + &entry("any_app::AnyApp::new(project_app::app())")
            } else {
                module + "type HostApp = project_app::App;\n" + &entry("HostApp::new()")
            }
        }
        Err(env::VarError::NotPresent) => {
            "type HostApp = kairux::gallery::GalleryApp;\n".to_owned() + &entry("HostApp::new()")
        }
        Err(error) => panic!("ruta de app.rs inválida: {error}"),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo define OUT_DIR"));
    fs::write(out.join("host_app.rs"), source).expect("escribir el punto de entrada Android");
}

/// Function the native entry point calls to create the application.
fn entry(expression: &str) -> String {
    format!("#[cfg(target_os = \"android\")]\nfn host_app() -> HostApp {{\n    {expression}\n}}\n")
}

/// Whether `app.rs` offers `fn app()` and no `App` type. A project
/// with both keeps using its type.
fn declares_only_app_function(code: &str) -> bool {
    let mut function = false;
    for line in code.lines().map(str::trim) {
        if line.starts_with("//") {
            continue;
        }
        let words: Vec<&str> = line
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|word| !word.is_empty())
            .collect();
        let declares = |keyword: &str, name: &str| {
            words
                .windows(2)
                .any(|pair| pair[0] == keyword && pair[1] == name)
        };
        if ["struct", "enum", "type"]
            .iter()
            .any(|keyword| declares(keyword, "App"))
            || (line.starts_with("pub") && words.contains(&"use") && words.contains(&"App"))
        {
            return false;
        }
        function |= declares("fn", "app");
    }
    function
}
