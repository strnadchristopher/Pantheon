# Isolated Electron plugin reference

This test oracle imports the four actual reference plugin modules and the
Electron desktop's UI primitives. Its SDK adapter supplies only checked-in
synthetic replies, storage and composer acknowledgements. It is not a replacement
for a full Electron-shell integration test. HTTPS image requests return the local
synthetic photo. No gateway, ticket, provider credential or installed user state
is loaded.

Build from the repository root after installing the desktop's locked dependencies:

```sh
node tools/gpui-parity/native-plugin-reference/build.mjs \
  "$HOME/.cache/noah-lanes/ref-plugins" "$PWD/.lane/reference-dist"
```

Run `electron.cjs` only inside a newly owned private Xvfb and D-Bus session,
with an isolated HOME and XDG directories. Set `PARITY_PRIVATE_DISPLAY=1`,
`PLUGIN_ORACLE_DIST` to the build directory and `PLUGIN_ORACLE_OUTPUT` to a new
artifact directory. Use the Electron executable in this worktree's desktop
node_modules. The entry point captures every viewport of the fixture board,
Quota, Memory and the appearance glyph picker. `*.json` contains synthetic
surface text and scroll measurements for inspection. It never edits the
reference modules.

Regenerate the native identity compatibility fixture with:

```sh
node tools/gpui-parity/native-plugin-reference/identity-vectors.mjs \
  "$HOME/.cache/noah-lanes/ref-plugins" > .lane/identity-vectors.json
```

This executes only the reference's pure block readers on synthetic nested and
Unicode controls. Compare the result with the checked-in native fixture before
changing the board-state identity implementation.
