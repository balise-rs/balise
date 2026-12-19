{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "{{cargo_path}}; exec balise audit --hook",
            "timeout": 900
          }
        ]
      }
    ]
  },
  "enabledMcpjsonServers": ["balise"],
  "permissions": {
    "allow": [
      "mcp__balise",
      "Bash(balise check)",
      "Bash(balise check:*)",
      "Bash(balise introspect)",
      "Bash(balise search:*)",
      "Bash(balise routes)",
      "Bash(balise schema)",
      "Bash(balise migrate)",
      "Bash(balise migrate --rename:*)",
      "Bash(balise migrate --drop:*)",
      "Bash(balise migrate --sql)",
      "Bash(balise migrate freeze)",
      "Bash(balise migrate freeze --breaking)",
      "Bash(balise rename:*)",
      "Bash(balise generate resource:*)",
      "Bash(balise seed:*)",
      "Bash(balise test)",
      "Bash(balise test:*)",
      "Bash(balise audit)",
      "Bash(balise audit:*)",
      "Bash(balise fix)",
      "Bash(balise fix:*)",
      "Bash(balise why:*)",
      "Bash(balise trace:*)",
      "Bash(balise logs)",
      "Bash(balise logs:*)",
{{#if mail}}      "Bash(balise mails)",
      "Bash(balise mails:*)",
{{/if}}{{#if front}}      "Bash(balise page:*)",
{{/if}}      "Bash(balise approve)",
      "Bash(balise approve:*)",
      "Bash(balise approvals)",
      "Bash(balise approvals:*)",
      "Bash(balise explain:*)",
      "Bash(balise dev start)",
      "Bash(balise dev status)",
      "Bash(balise dev stop)",
      "Bash(balise call:*)",
      "Bash(balise config check)",
      "Bash(balise config check:*)"
    ],
    "deny": [
      "Bash(cargo add:*)",
{{#if front}}      "Bash(pnpm add:*)",
      "Bash(pnpm install:*)",
      "Bash(npm install:*)",
      "Bash(yarn add:*)",
      "Edit(frontend/src/balise/**)",
      "Write(frontend/src/balise/**)",
{{/if}}      "Edit(.balise/policy.toml)",
      "Write(.balise/policy.toml)",
      "Edit(.balise/approvals.toml)",
      "Write(.balise/approvals.toml)",
      "Edit(perf-baseline.toml)",
      "Write(perf-baseline.toml)"
    ]
  }
}
