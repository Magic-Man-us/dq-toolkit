# Get started

Choose your environment to get started. Most surfaces require a subscription
or a console account to use Claude Code in your daily workflow.

<Tabs>
  <Tab title="Terminal">
    The full-featured CLI for working with Claude Code directly in your terminal.
    Edit files, run commands, and manage your entire project from the command line.

    To install Claude Code, use one of the following methods:

    <Tabs>
      <Tab title="Native Install">
        **macOS, Linux, WSL:**

        ```bash
        curl -fsSL https://claude.ai/install.sh | bash
        ```

        **Windows PowerShell:**

        ```powershell
        irm https://claude.ai/install.ps1 | iex
        ```

        <Info>
          Native installations automatically update in the background to keep
          you on the latest version without any manual intervention required.
        </Info>
      </Tab>

      <Tab title="Homebrew">
        ```bash
        brew install --cask claude-code
        ```

        Homebrew installations do not auto-update. Run brew upgrade claude-code
        periodically to stay current with the latest released version.
      </Tab>
    </Tabs>
  </Tab>

  <Tab title="VS Code">
    The VS Code extension provides inline diffs, at-mentions, plan review, and
    conversation history directly inside your editor for a seamless experience.
  </Tab>
</Tabs>

## Choose your surface

| I want to...                            | Best option                       |
| --------------------------------------- | --------------------------------- |
| Continue a session from another device  | Remote Control over the network   |
| Run Claude on a recurring schedule       | Routines or scheduled desktop tasks |
| Automate pull-request reviews and triage | GitHub Actions or GitLab pipelines |
