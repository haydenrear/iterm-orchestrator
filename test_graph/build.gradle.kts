plugins {
    id("com.hayden.testgraphsdk.graph")
}

/**
 * Example test graphs.
 *
 * Each `testGraph("name") { ... }` registers a graph task. Prefer the
 * upstream skill wrapper for normal use:
 *   <skill>/scripts/run.py smoke
 *
 * Inside a graph:
 *   node("path/to/script")              add a script, describe to get its spec
 *       .dependsOn("extra.id")          ADD a dep on top of what the script declared
 *       .tags("regression")             tighten with extra tags
 *       .timeout("90s")                 override timeout
 *
 * Both dependency sources feed the topo sort: the script's self-declared
 * `dependsOn` (via describe) PLUS the DSL's `.dependsOn(...)` overlays.
 * The DSL can only add edges — it can never hide one the script declared.
 *
 * Transitives (scripts not listed in the DSL but referenced via dependsOn)
 * are resolved from any registered `sourcesDir`.
 *
 * Inspect / run:
 *   <skill>/scripts/discover.py
 *   <skill>/scripts/discover.py smoke
 *   <skill>/scripts/run.py smoke
 *   <skill>/scripts/run.py --all
 */
validationGraph {
    sourcesDir("sources")

    // The iterm-orchestrator daemon in a Linux container with the fake iTerm backend and a
    // stand-in agent: hooks in; session records, projects (deduped by repository, worktrees
    // subsumed), actions queued for the agent, user precedence, attention, MCP, closure and
    // harvest, spawned agents, the hourly/daily schedule and recovery after a restart out.
    // Never touches the host's iTerm2. Testbeds and fixtures are pulled transitively.
    testGraph("itermOrchestratorRemote") {
        node("sources/iterm_orchestrator_remote_lifecycle.py")
    }

    testGraph("itermOrchestratorContainer") {
        node("sources/iterm_orchestrator_session_state_machine.py")
        node("sources/iterm_orchestrator_actions_on_completion.py")
        node("sources/iterm_orchestrator_user_precedence.py")
        node("sources/iterm_orchestrator_attention_waiting.py")
        node("sources/iterm_orchestrator_mcp_contract.py")
        node("sources/iterm_orchestrator_projects_deduped.py")
        node("sources/iterm_orchestrator_session_closure.py")
        node("sources/iterm_orchestrator_agents_spawned.py")
        node("sources/iterm_orchestrator_codex_tracked.py")
        node("sources/iterm_orchestrator_sessions_stay_bound.py")
        node("sources/iterm_orchestrator_schedule_runs.py")
        node("sources/iterm_orchestrator_remote_lifecycle.py")
        node("sources/iterm_orchestrator_reopen_after_restart.py")
        node("sources/iterm_orchestrator_evidence.py")
    }
}

/*
 * IMPORTING USER CODE
 * -------------------
 * If this scaffold lives at <user-project>/test_graph/, node scripts in
 * sources/ can reach user code via `../..`. See:
 *   - <skill>/references/workflows.md, "Import User Code"
 *   - sources/AppRunning.java   (example JBang //SOURCES / //DEPS block)
 *   - sources/user_seeded.py    (example uv [tool.uv.sources] block)
 *
 * No DSL changes are needed here — imports are a property of the node
 * script, not of the graph that composes the scripts.
 */
