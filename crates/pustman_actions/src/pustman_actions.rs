//! Every PRD action, declared once here (the `zed_actions` pattern), plus the
//! loader that binds the default keymaps from `assets/keymaps/`. Feature crates implement
//! the handlers for these actions; keymap JSON refers to an action as `namespace::Name`,
//! so action names are stable API — renaming one breaks user keymaps.
//!
//! Each action namespace is its own module so that actions sharing a short name
//! (`palette::Toggle`, `quick_open::Toggle`) can coexist.

mod keymap;

pub use keymap::load_default_keymap;

/// Workspace-level commands: tabs, docks, workspaces and saving.
pub mod workspace {
    gpui::actions!(
        workspace,
        [
            /// Creates a new request and opens it in a tab.
            NewRequest,
            /// Creates a new GraphQL request and opens it in a tab.
            NewGraphQlRequest,
            /// Creates a new WebSocket request and opens it in a tab.
            NewWebSocketRequest,
            /// Creates a new Socket.IO request and opens it in a tab.
            NewSocketIoRequest,
            /// Creates a new gRPC request and opens it in a tab.
            NewGrpcRequest,
            /// Opens a new tab.
            NewTab,
            /// Closes the active tab.
            CloseTab,
            /// Activates the next tab.
            NextTab,
            /// Activates the previous tab.
            PreviousTab,
            /// Shows or hides the left dock (collections, environments, history).
            ToggleSidebar,
            /// Shows or hides the console in the bottom dock.
            ToggleConsole,
            /// Opens a workspace from disk.
            OpenWorkspace,
            /// Creates a new workspace.
            CreateWorkspace,
            /// Opens a recently used workspace.
            OpenRecent,
            /// Saves the active request.
            Save,
            /// Saves every open request.
            SaveAll,
        ]
    );
}

/// Window chrome: commands about the window itself rather than what it shows.
pub mod window {
    gpui::actions!(
        window,
        [
            /// Closes the window, asking about unsaved changes first.
            CloseWindow,
            /// Moves keyboard focus to the next tab stop (Tab).
            FocusNext,
            /// Moves keyboard focus to the previous tab stop (Shift-Tab).
            FocusPrevious,
        ]
    );
}

/// Bulk tab closing: the tab context menu's "close" variants, run on the active tab from
/// the command palette and on the right-clicked tab from its menu. Each goes through the
/// same per-tab close path as `workspace::CloseTab`.
pub mod tabs {
    gpui::actions!(
        tabs,
        [
            /// Closes every tab except the active one.
            CloseOtherTabs,
            /// Closes every tab to the right of the active one.
            CloseTabsToTheRight,
            /// Closes every tab.
            CloseAllTabs,
            /// Pins the active tab, or unpins it if it is pinned. A pinned tab sorts first
            /// and is never closed by the close commands.
            TogglePinTab,
        ]
    );
}

/// Request editor commands: sending, cancelling and the URL bar.
pub mod request {
    gpui::actions!(
        request,
        [
            /// Sends the request, or connects the session.
            Send,
            /// Cancels the in-flight request or session.
            Cancel,
            /// Moves focus to the URL bar.
            FocusUrlBar,
            /// Copies the request as a cURL command.
            CopyAsCurl,
            /// Pastes a cURL command into the request editor.
            PasteCurl,
            /// Enables or disables TLS verification for this request.
            ToggleTlsVerify,
            /// Sets or clears the proxy's username and password in the keychain.
            SetProxyPassword,
            /// Sets or clears a client certificate's PFX passphrase in the keychain.
            SetCertificatePassphrase,
        ]
    );
}

/// Response viewer commands.
pub mod response {
    gpui::actions!(
        response,
        [
            /// Finds text in the response body.
            Find,
            /// Saves the response body to a file.
            SaveBody,
            /// Copies the response body to the clipboard.
            CopyBody,
        ]
    );
}

/// Command palette.
pub mod palette {
    gpui::actions!(
        palette,
        [
            /// Opens or closes the command palette.
            Toggle,
        ]
    );
}

/// Quick open (fuzzy request switcher).
pub mod quick_open {
    gpui::actions!(
        quick_open,
        [
            /// Opens or closes quick open.
            Toggle,
        ]
    );
}

/// Environment picker.
pub mod environment {
    gpui::actions!(
        environment,
        [
            /// Picks the active environment.
            SelectEnvironment,
            /// Shows the variables the active environment resolves.
            QuickLook,
        ]
    );

    /// Opens the variables editor on the active scope with the cursor in one secret's
    /// masked value field: what the `UnresolvedSecret` error panel's "Set <name>"
    /// button dispatches. `name` is the variable key — never its value — and it is the
    /// lookup, not a display string: the editor aims at the row that carries it.
    //
    // `gpui` re-exports the `schemars` its own `Action` schema API is built on
    // (`gpui::private` is the re-export macro-generated code names); the derive's
    // generated schema impl resolves through this alias, so no new dependency appears.
    use gpui::private::schemars;

    #[derive(
        Clone, PartialEq, Eq, Debug, serde::Deserialize, schemars::JsonSchema, gpui::Action,
    )]
    #[action(namespace = environment)]
    pub struct EditSecret {
        /// The variable key whose secret row takes the cursor.
        #[serde(default)]
        pub name: String,
    }
}

/// The variables editor's answers.
pub mod variables {
    /// The variables editor saved the variable a "Use variable" picker asked it to add
    ///: `ticket` is the one the asking field handed `env_editor::Open`, `name` the
    /// key the variable was saved under — never its value. The field that holds the ticket
    /// binds itself to `{{name}}`.
    ///
    /// `no_json`: the editor dispatches it in code only, so it is never built from a
    /// keymap and the command palette (which lists what it can build) never offers it.
    #[derive(Clone, PartialEq, Eq, Debug, gpui::Action)]
    #[action(namespace = variables, no_json)]
    pub struct VariableCreated {
        /// The ticket the asking field opened the editor with.
        pub ticket: u64,
        /// The saved variable's key.
        pub name: String,
    }
}

/// History panel.
pub mod history {
    gpui::actions!(
        history,
        [
            /// Moves focus to the history panel.
            Focus,
        ]
    );
}

/// Console (debug log).
pub mod console {
    gpui::actions!(
        console,
        [
            /// Removes every console entry.
            Clear,
            /// Pauses or resumes the console log.
            Pause,
            /// Exports the console entries as a HAR file.
            ExportHar,
        ]
    );
}

/// The Message log of a streaming session (REQ-LOG-03).
pub mod message_log {
    gpui::actions!(
        message_log,
        [
            /// Moves focus to the Message log's search field.
            FocusSearch,
            /// Lists only sent messages, or every direction again.
            FilterSent,
            /// Lists only received messages, or every direction again.
            FilterReceived,
            /// Lists only text messages, or every type again.
            FilterText,
            /// Lists only JSON messages, or every type again.
            FilterJson,
            /// Lists only binary messages, or every type again.
            FilterBinary,
            /// Lists only protocol events, or every type again.
            FilterEvents,
            /// Removes the search text and every filter.
            ClearFilters,
            /// Stops the Message log following new messages to the bottom.
            Pause,
            /// Follows new messages to the bottom again.
            Resume,
            /// Asks to remove every message from the Message log.
            Clear,
            /// Removes every message from the Message log.
            ConfirmClear,
            /// Keeps the messages after all.
            CancelClear,
            /// Copies the selected message's payload.
            CopyPayload,
            /// Exports the session as JSON lines.
            Export,
        ]
    );
}

/// Cookie jar.
pub mod cookies {
    gpui::actions!(
        cookies,
        [
            /// Opens the cookie jar.
            Manage,
        ]
    );
}

/// Import and export.
pub mod import_export {
    gpui::actions!(
        import_export,
        [
            /// Imports a collection or environment.
            Import,
            /// Exports a collection or environment.
            Export,
        ]
    );
}

/// The git panel (REQ-COLLAB-04).
pub mod git {
    gpui::actions!(
        git,
        [
            /// Shows or hides the git panel.
            TogglePanel,
            /// Stages the selected changes.
            StageSelected,
            /// Unstages the selected changes.
            UnstageSelected,
            /// Commits the staged changes.
            Commit,
            /// Fetches from the remote.
            Fetch,
            /// Pulls from the remote.
            Pull,
            /// Pushes to the remote.
            Push,
            /// Switches to another branch.
            SwitchBranch,
            /// Creates a new branch.
            CreateBranch,
            /// Shows the diff of the selected item.
            ShowItemDiff,
        ]
    );
}

/// GraphQL schema and subscriptions.
pub mod graphql {
    gpui::actions!(
        graphql,
        [
            /// Fetches the schema by introspection.
            FetchSchema,
            /// Shows or hides the schema explorer.
            ToggleSchemaExplorer,
            /// Starts the subscription.
            Subscribe,
            /// Stops the subscription.
            Unsubscribe,
        ]
    );
}

/// The app's own updates: a manual release check (Help › Check for Updates).
pub mod updates {
    gpui::actions!(
        updates,
        [
            /// Checks GitHub for a newer Pustman release now and reports the answer.
            CheckForUpdates,
            /// Opens the guide to contributing with an AI agent on GitHub.
            OpenContribute,
        ]
    );
}

#[cfg(test)]
#[path = "pustman_actions_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "feature_actions_tests.rs"]
mod feature_actions_tests;
