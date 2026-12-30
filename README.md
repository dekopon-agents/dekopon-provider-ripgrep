# ripgrep for Dekopon

Gives a [Dekopon](https://github.com/dekopon-agents/dekopon) agent `rg`. It searches text piped to it, and
the files of the conversation's workspace, which plugins such as
[fs](https://github.com/dekopon-agents/dekopon-provider-fs) and
[git](https://github.com/dekopon-agents/dekopon-provider-git) fill. It only reads, needs no account and
makes no network call.

## Install

These steps add it to Dekopon's [starter](https://github.com/dekopon-agents/dekopon#try-it). Run them in
the directory `render.py` made. They need Dekopon 0.134.0 or later.

1. Download the plugin and check it.

   ```sh
   cd providers
   base=https://github.com/dekopon-agents/dekopon-provider-ripgrep/releases/latest/download
   curl -fsSLO "$base/ripgrep-provider.wasm"
   curl -fsSLO "$base/ripgrep-provider.wasm.sha256"
   chmod go-w ripgrep-provider.wasm
   shasum -a 256 -c ripgrep-provider.wasm.sha256
   cd ..
   ```

2. In `broker.yaml`, keep the local-only `cli-probe` and its grants. Add this under `providers:`

   ```yaml
     - providers/ripgrep-provider.wasm
   ```

   Add this under `capabilities:`, with its indentation. `ripgrep.search` is piped text and needs nothing
   more. `ripgrep.search-workspace` is the files.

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

5. Check the files.

   ```sh
   dekopon-brokerd check broker.yaml
   ```

   Start the broker and the gateway as the starter shows, and ask.

   ```sh
   dekopon-gatewayd fauxlack post --from alice --in dalice 'Run: printf "one\ntwo\n" | rg -n two'
   ```

**Managed brokers.** Use this path only if every provider is available from a registry.
Skip the local Wasm steps and [install](https://dekopon-agents.github.io/providers/ship/#install)
`ghcr.io/dekopon-agents/provider-ripgrep` by digest in your full `providers.yaml`.
Keep your broker's `providerSet` and use the ripgrep capabilities, storage and Cedar grant above
for your principal and agent.
Use a private `check-store` directory separate from the live store.

```sh
mkdir -m 700 check-store
dekopon-brokerd check broker.yaml --provider-set providers.yaml --store check-store
```

## Where it differs from rg

- It reads no ignore file, so it also finds what `.gitignore` or `.rgignore` hides from native `rg`.
- It doesn't strip a byte order mark, so `^needle` misses the first line of a file that starts with one,
  and it doesn't decode UTF-16.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you choose.

Report a security hole [privately, in the main repository](https://github.com/dekopon-agents/dekopon/security/advisories/new),
not in a public issue.
