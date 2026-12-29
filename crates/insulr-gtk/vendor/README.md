# Vendored files

Viewers (`src/viewer.rs`) build these into the binary so they work
offline. Each directory has the project's license.

| Directory | Project | Version | Files |
|---|---|---|---|
| `github-markdown-css` | [github-markdown-css](https://github.com/sindresorhus/github-markdown-css), MIT | 5.9.0 | `github-markdown-light.css` and `github-markdown-dark.css`, unchanged |
| `mermaid` | [Mermaid](https://github.com/mermaid-js/mermaid), MIT | 12.4.1 | `dist/mermaid.min.js`, gzipped |
| `mathjax` | [MathJax](https://github.com/mathjax/MathJax), Apache 2.0 | 3.2.2 | `es5/tex-svg-full.js`, gzipped |
| `octicons` | [Octicons](https://github.com/primer/octicons), MIT | 19.44.0 | the paths of a few icons, copied into `src/viewer.rs`, `src/viewer/page.js` and `src/viewer/media.rs` |
| `starry-night` | [starry-night](https://github.com/wooorm/starry-night), MIT | 3.12.0 | the table from TextMate scopes to GitHub's `pl-` classes in `lib/theme.js`, copied into `src/viewer/render.rs` |

MathJax 3 rather than 4: version 4's SVG output loads font data from a CDN
for characters outside its base set, and 3's full bundle has everything.

Mermaid 12 rather than 13, which came out on 16 December 2026 as a
rewrite.

To update one, change its version in the table and run `scripts/vendor.sh`,
which downloads the files, and checks what's copied into the source
against that version. `scripts/vendor.sh --check` lists the newer versions
and the advisories for these.
