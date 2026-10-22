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

    // The orc daemon in a Linux container with the fake iTerm backend: hooks in, session
    // records, actions, user precedence, attention, MCP and pane closure out. Never touches
    // the host's iTerm2. Testbeds and fixtures are pulled transitively.
    testGraph("orcContainer") {
        node("sources/orc_session_state_machine.py")
        node("sources/orc_actions_on_completion.py")
        node("sources/orc_user_precedence.py")
        node("sources/orc_attention_waiting.py")
        node("sources/orc_mcp_contract.py")
        node("sources/orc_pane_closed.py")
        node("sources/orc_evidence.py")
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
