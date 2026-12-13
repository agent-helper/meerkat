use meerkat_host::runtime::{Provider, RuntimePaths};

/// Reads each installed Agent's account usage as the Host does without a session: a CLI
/// started for it (Claude Code without settings, so no hooks, and without a saved session)
/// and a read-only app-server. No model requests; prints what was read.
#[test]
#[ignore = "explicit local installation usage reads only; no model requests"]
fn live_installed_account_usage() {
    let none = RuntimePaths::default();
    for provider in [Provider::Codex, Provider::Claude] {
        let usage = meerkat_host::adapters::read_account_usage(provider, &none, &none, None)
            .unwrap_or_else(|error| panic!("{}: {error}", provider.label()));
        println!(
            "{}: plan {:?}, limits {}",
            provider.label(),
            usage.plan,
            usage.plan_limits
        );
        for window in &usage.windows {
            println!(
                "  {:?} {:?} {}% resets {:?} ({:?} min)",
                window.kind,
                window.scope,
                window.used.percent(),
                window.resets_at,
                window.duration_minutes
            );
        }
        assert!(usage.read_at_ms > 0);
    }
}

#[test]
#[ignore = "requires an installed, signed-in Antigravity CLI"]
fn reads_real_antigravity_account_quota_without_a_prompt() {
    let none = RuntimePaths::default();
    let usage =
        meerkat_host::adapters::read_account_usage(Provider::Antigravity, &none, &none, None)
            .unwrap();
    assert!(usage.plan_limits && !usage.windows.is_empty());
    eprintln!("Antigravity returned {} quota windows", usage.windows.len());
}
