#[path = "../src/project.rs"]
mod project;
#[path = "../src/supervisor.rs"]
mod supervisor;
#[path = "../src/win.rs"]
mod win;

#[test]
#[ignore = "requires the caller to provide the actual WILL&DONE project folder"]
fn selected_willanddone_has_current_nuxt_metadata() {
    let folder = std::env::var_os("STEVE_RC_WILLANDDONE_FOLDER").expect("supply the test folder");
    let draft = project::inspect(std::path::Path::new(&folder)).expect("read project metadata");
    assert!(draft.name.eq_ignore_ascii_case("willanddone"));
    let analysis = draft.analysis.expect("technical metadata exists");
    assert!(analysis.framework.as_deref().is_some_and(|name| name.contains("Nuxt")));
    assert_eq!(analysis.language.as_deref(), Some("TypeScript"));
    assert_eq!(analysis.styling.as_deref(), Some("Tailwind CSS"));
    assert_eq!(analysis.package_manager.as_deref(), Some("npm"));
    assert!(analysis.scripts.iter().any(|script| script.name == "dev"));
    assert_eq!(analysis.recommended_url.as_deref(), Some("http://localhost:3000"));
}
