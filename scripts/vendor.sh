#!/usr/bin/env bash
# Downloads the files in crates/insulr-gtk/vendor again, at the versions
# the table in its README.md names, with each project's license. To update
# one, change its version there and run this. The Octicons paths and
# starry-night's table are copied into the viewers' source by hand, so for
# those it checks that the copies are what the version has.
#
#   scripts/vendor.sh           write the files
#   scripts/vendor.sh --check   compare them instead, and list the newer
#                               versions there are and the advisories npm
#                               has for these, and for the DOMPurify that
#                               Mermaid has built in
#
# It exits with 1 when a file or a copy isn't what its version has. An
# advisory or a newer version is only listed, as either may not matter
# here. It needs curl, python3 and the network. Run scripts/notices.sh
# after an update.
set -euo pipefail
cd "$(dirname "$0")/.."

check=false
case ${1:-} in
"") ;;
--check) check=true ;;
*) echo "vendor: unknown option $1" >&2; exit 2 ;;
esac

vendor=crates/insulr-gtk/vendor
work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-vendor.XXXXXX")
trap 'rm -r "$work"' EXIT
status=0

# version DIR, from the README's table.
version() {
  local found
  found=$(sed -n "s/^| \`$1\` |[^|]*| \([0-9][0-9.]*\) |.*/\1/p" "$vendor/README.md")
  [[ -n $found ]] || { echo "vendor: $vendor/README.md has no version for $1" >&2; exit 2; }
  echo "$found"
}

# fetch PACKAGE@VERSION/PATH FILE
fetch() {
  curl -sSf --retry 2 -m 120 -o "$work/$2" "https://cdn.jsdelivr.net/npm/$1"
}

# put FETCHED FILE: writes a file, gzipped when its name says so, or
# compares it. What's in a gzipped one is compared, since another gzip
# packs the same bytes differently.
put() {
  local from=$work/$1 to=$vendor/$2 same=false
  if [[ $to == *.gz ]]; then
    gzip -dc "$to" 2>/dev/null | cmp -s - "$from" && same=true
  else
    cmp -s "$from" "$to" && same=true
  fi
  if $same; then
    echo "same     $2"
  elif $check; then
    echo "DIFFERS  $2"
    status=1
  else
    if [[ $to == *.gz ]]; then gzip -9nc "$from" >"$to"; else cp "$from" "$to"; fi
    echo "wrote    $2"
  fi
}

css=$(version github-markdown-css)
mermaid=$(version mermaid)
mathjax=$(version mathjax)
octicons=$(version octicons)
starry=$(version starry-night)

fetches=()
fetch "github-markdown-css@$css/github-markdown-light.css" light.css & fetches+=($!)
fetch "github-markdown-css@$css/github-markdown-dark.css" dark.css & fetches+=($!)
fetch "github-markdown-css@$css/license" css.license & fetches+=($!)
fetch "mermaid@$mermaid/dist/mermaid.min.js" mermaid.js & fetches+=($!)
fetch "mermaid@$mermaid/LICENSE" mermaid.license & fetches+=($!)
fetch "mathjax@$mathjax/es5/tex-svg-full.js" mathjax.js & fetches+=($!)
fetch "mathjax@$mathjax/LICENSE" mathjax.license & fetches+=($!)
fetch "@primer/octicons@$octicons/build/data.json" octicons.json & fetches+=($!)
fetch "@primer/octicons@$octicons/LICENSE" octicons.license & fetches+=($!)
fetch "@wooorm/starry-night@$starry/lib/theme.js" theme.js & fetches+=($!)
fetch "@wooorm/starry-night@$starry/license" starry.license & fetches+=($!)
for pid in "${fetches[@]}"; do
  wait "$pid" || { echo "vendor: a download failed, so nothing was written" >&2; exit 1; }
done

put light.css github-markdown-css/github-markdown-light.css
put dark.css github-markdown-css/github-markdown-dark.css
put css.license github-markdown-css/LICENSE
put mermaid.js mermaid/mermaid.min.js.gz
put mermaid.license mermaid/LICENSE
put mathjax.js mathjax/tex-svg-full.js.gz
put mathjax.license mathjax/LICENSE
put octicons.license octicons/LICENSE
put starry.license starry-night/LICENSE

python3 -I - "$work" <<'PY' || status=1
import json, pathlib, re, sys

work = pathlib.Path(sys.argv[1])
viewer = pathlib.Path("crates/insulr-gtk/src/viewer")
wrong = 0

icons = json.loads((work / "octicons.json").read_text())
known = {
    path
    for icon in icons.values()
    for size in icon["heights"].values()
    for path in re.findall(r'd="([^"]+)"', size["path"])
}
copied = 0
for file in [viewer.with_suffix(".rs"), viewer / "media.rs", viewer / "page.js"]:
    for path in re.findall(r'<path d=\\?"([^"\\]+)', file.read_text()):
        copied += 1
        if path not in known:
            wrong += 1
            print(f"DIFFERS  an icon in {file}: {path[:40]}")
if not copied:
    wrong += 1
    print("DIFFERS  no icons were found in the viewers' source")

theirs = dict(re.findall(r"^\s*'?([\w.-]+)'?:\s*'(pl-[\w-]+)'", (work / "theme.js").read_text(), re.M))
source = (viewer / "render.rs").read_text()
table = source[source.index("const SCOPE_CLASSES"):]
ours = re.findall(r'\("([^"]+)", "(pl-[^"]+)"\)', table[: table.index("];")])
for scope, name in ours:
    if theirs.get(scope) != name:
        wrong += 1
        print(f"DIFFERS  {scope} is {name} in render.rs, and {theirs.get(scope)} in starry-night")
if not ours:
    wrong += 1
    print("DIFFERS  no scopes were found in render.rs")
if not wrong:
    print(f"same     {copied} icon paths and {len(ours)} scopes copied into the source")
sys.exit(1 if wrong else 0)
PY

if $check; then
  purify=$(grep -oE 'DOMPurify [0-9]+\.[0-9]+\.[0-9]+' "$work/mermaid.js" | head -n 1 | cut -d' ' -f2 || true)
  python3 -I - "github-markdown-css=$css" "mermaid=$mermaid" "mathjax=$mathjax" "@primer/octicons=$octicons" \
    "@wooorm/starry-night=$starry" "dompurify=$purify" <<'PY'
import json, sys, urllib.request

registry = "https://registry.npmjs.org/"
have = dict(arg.rsplit("=", 1) for arg in sys.argv[1:])
have = {name: version for name, version in have.items() if version}


def ask(path, body=None):
    request = urllib.request.Request(registry + path, body, {"content-type": "application/json"})
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.load(answer)


print()
for name, version in have.items():
    latest = ask(name.replace("/", "%2f") + "/latest")["version"]
    print(f"{name} {version}" + ("" if latest == version else f", and the latest is {latest}"))
body = json.dumps({name: [version] for name, version in have.items()}).encode()
found = ask("-/npm/v1/security/advisories/bulk", body)
print()
for name, advisories in found.items():
    for advisory in advisories:
        print(f"{name} {have[name]}: {advisory['severity']}, {advisory['title']} {advisory['url']}")
if not found:
    print("npm has no advisories for these versions")
PY
fi
exit $status
