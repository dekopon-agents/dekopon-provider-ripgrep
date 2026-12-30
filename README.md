# ripgrep for Dekopon

Gives a [Dekopon](https://github.com/dekopon-agents/dekopon) agent `rg`. It searches text piped to it, and
the files of the conversation's workspace, which plugins such as
[fs](https://github.com/dekopon-agents/dekopon-provider-fs) and
[git](https://github.com/dekopon-agents/dekopon-provider-git) fill. It only reads, needs no account and
makes no network call.

## Install

These steps add it to Dekopon's [starter](https://github.com/dekopon-agents/dekopon#try-it). Run them in
the directory `render.py` made. They need Dekopon 0.134.0 or later.

1. Choose one way to install ripgrep.

   **Local file.** Download the plugin and check it.

   ```sh
   cd providers
   base=https://github.com/dekopon-agents/dekopon-provider-ripgrep/releases/latest/download
   curl -fsSLO "$base/ripgrep-provider.wasm"
   curl -fsSLO "$base/ripgrep-provider.wasm.sha256"
   chmod go-w ripgrep-provider.wasm
   shasum -a 256 -c ripgrep-provider.wasm.sha256
   cd ..
   ```

   In `broker.yaml`, add this under `providers:`

   ```yaml
     - providers/ripgrep-provider.wasm
   ```

   **By digest.** [Install](https://dekopon-agents.github.io/providers/ship/#install)
   `ghcr.io/dekopon-agents/provider-ripgrep` in your full `providers.yaml`, keeping the starter's
   `cli-probe`. In `broker.yaml`, replace the entire `providers:` list with
   `providerSet: {lockPath: providers.lock.yaml, storePath: store}`.

2. For either install, add this under `capabilities:` in `broker.yaml`, with its indentation.
   `ripgrep.search` is piped text and needs nothing more. `ripgrep.search-workspace` is the files.

   ```yaml
     ripgrep:
       constraints: {timeoutMs: 10000}
       capabilities:
         ripgrep.search: {}
         ripgrep.search-workspace:
           constraints:
             storage: {interface: workspace, access: read-only, scope: shared-conversation}
   ```

   If the file has no `storage:` yet, add this at the end, against the left margin. It says where the
   broker keeps the files.

   ```yaml
   storage:
     rootPath: storage
     maxRootBytes: 2147483648
     maxNamespaceBytes: 67108864
     maxFileBytes: 16777216
     maxOpenHandles: 256
   ```

3. Add this to `policies.cedar`. It lets `alice` use the command through the agent `starter`.

   ```cedar
   @id("starter-ripgrep")
   permit(principal == Dekopon::Principal::"alice",
          action in [Dekopon::Action::"ripgrep.search", Dekopon::Action::"ripgrep.search-workspace"],
          resource == Dekopon::Provider::"ripgrep")
   when { context has via && context.via == "dekopon-gatewayd"
        && context has agent && context.agent == "starter" };
   ```

4. In `catalog.yaml`, the agent's `instructions` say it has one command
   and nothing else. Change both: it can also run `rg`,
   starting with `rg --help`.

5. Check the install.

   **Local file**

   ```sh
   dekopon-brokerd check broker.yaml
   ```

   **By digest.** Use a private check directory separate from the live `store`.

   ```sh
   dekopon-brokerd check broker.yaml --provider-set providers.yaml --store check-store
   ```

   Start the broker and the gateway as the starter shows, and ask.

   ```sh
   dekopon-gatewayd fauxlack post --from alice --in dalice 'Run: printf "one\ntwo\n" | rg -n two'
   ```

## Where it differs from rg

- It reads no ignore file, so it also finds what `.gitignore` or `.rgignore` hides from native `rg`.
- It doesn't strip a byte order mark, so `^needle` misses the first line of a file that starts with one,
  and it doesn't decode UTF-16.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you choose.

Report a security hole [privately, in the main repository](https://github.com/dekopon-agents/dekopon/security/advisories/new),
not in a public issue.
