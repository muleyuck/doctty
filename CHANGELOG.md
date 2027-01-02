# Changelog

## [0.5.0](https://github.com/muleyuck/doctty/compare/v0.4.0...v0.5.0) (2027-01-02)


### Features

* follow links by clicking in the interactive view ([#170](https://github.com/muleyuck/doctty/issues/170)) ([1d2ef85](https://github.com/muleyuck/doctty/commit/1d2ef85ee79249a243f2a9138666b803b1ea5fdf))
* ignore unsupported HTML tags and show their content, as github.com does ([#178](https://github.com/muleyuck/doctty/issues/178)) ([b14f6aa](https://github.com/muleyuck/doctty/commit/b14f6aa5a38a39ee29253f3774780df0c62cf348)), closes [#71](https://github.com/muleyuck/doctty/issues/71)
* render HTML tables ([#179](https://github.com/muleyuck/doctty/issues/179)) ([e0fa1a4](https://github.com/muleyuck/doctty/commit/e0fa1a4d51ccc754e4d6866b160e11e56fb91ae1))
* show files that are not Markdown as source code ([#164](https://github.com/muleyuck/doctty/issues/164)) ([59c17cd](https://github.com/muleyuck/doctty/commit/59c17cdd15ab420c797e418c7e24301bdb269991))


### Bug Fixes

* draw text in the system font, as github.com does ([#173](https://github.com/muleyuck/doctty/issues/173)) ([9f460a1](https://github.com/muleyuck/doctty/commit/9f460a1da318f133849d2ff3335052fde768a806))
* match github.com's links, alert icons and rules ([#172](https://github.com/muleyuck/doctty/issues/172)) ([e43dce7](https://github.com/muleyuck/doctty/commit/e43dce78f46ae3c3a07801b65ac5dbb7da99a38b))
* render common raw HTML forms that were shown as source ([#169](https://github.com/muleyuck/doctty/issues/169)) ([2fb3061](https://github.com/muleyuck/doctty/commit/2fb306152ea918073870868ab8cd50abaef8aa53))

## [0.4.0](https://github.com/muleyuck/doctty/compare/v0.3.0...v0.4.0) (2026-12-27)


### Features

* draw TeX math as MathML like github.com places it ([#146](https://github.com/muleyuck/doctty/issues/146)) ([968aa1d](https://github.com/muleyuck/doctty/commit/968aa1de54f28fce70a7cd58516520e313d826c3))
* render b, strong, em, i, code and kbd in raw HTML ([#81](https://github.com/muleyuck/doctty/issues/81)) ([285eeeb](https://github.com/muleyuck/doctty/commit/285eeeb93f500d325f5d520083c0aecba73b6712)), closes [#72](https://github.com/muleyuck/doctty/issues/72)
* render only supported raw HTML and show the rest as Markdown source ([#68](https://github.com/muleyuck/doctty/issues/68)) ([aca4dbc](https://github.com/muleyuck/doctty/commit/aca4dbc36b24a8ad5d49b1d84bc985e5542edcdf))


### Bug Fixes

* build the Swift helper for macOS 15 whatever runner builds it ([#153](https://github.com/muleyuck/doctty/issues/153)) ([72560fe](https://github.com/muleyuck/doctty/commit/72560fe15178bec2bf77d0f9bd17bed3cf3b8b9a))
* capture full WebKit tiles so the document end renders sharply ([#112](https://github.com/muleyuck/doctty/issues/112)) ([bb50548](https://github.com/muleyuck/doctty/commit/bb505481fce7c4d1a8443067a9b35e10ce22ad77))
* clear Clippy errors in the macOS-only renderer and lint it in CI ([#107](https://github.com/muleyuck/doctty/issues/107)) ([1137ebe](https://github.com/muleyuck/doctty/commit/1137ebede17c97823f19efe8fea4e3c099d525ea))
* color code fences with github.com's pl-* classes ([#142](https://github.com/muleyuck/doctty/issues/142)) ([76edd4f](https://github.com/muleyuck/doctty/commit/76edd4fc120ad52764bb037b5d5df8f5d15efd33))
* drop keys queued during a rich-view reload ([#86](https://github.com/muleyuck/doctty/issues/86)) ([c6d4871](https://github.com/muleyuck/doctty/commit/c6d4871b691f02496fac1b8feb5e447dc4e64ddf))
* drop the line break between $$ blocks as github.com does ([#148](https://github.com/muleyuck/doctty/issues/148)) ([331bf02](https://github.com/muleyuck/doctty/commit/331bf02b483a5789a0f0f6b8479afc1cc0272b8f))
* give each Mermaid diagram its own SVG id so styles stay apart ([#154](https://github.com/muleyuck/doctty/issues/154)) ([e2c5c16](https://github.com/muleyuck/doctty/commit/e2c5c165faadf5b12426b0bd3902bd23b1e03de7))
* hide HTML comments as github.com does ([#156](https://github.com/muleyuck/doctty/issues/156)) ([8941299](https://github.com/muleyuck/doctty/commit/894129918dc5c8b98760f4c9503530edc0d29e1c))
* keep blocks nested in quotes, lists, callouts and footnotes ([#75](https://github.com/muleyuck/doctty/issues/75)) ([2a5f774](https://github.com/muleyuck/doctty/commit/2a5f774076d46c2641f2cf0dd514cb1a52efb6bc)), closes [#69](https://github.com/muleyuck/doctty/issues/69)
* keep full tile resolution outside Herdr panes ([#82](https://github.com/muleyuck/doctty/issues/82)) ([ff47431](https://github.com/muleyuck/doctty/commit/ff474317938a17ed1b36de3485c6870f8c9bc5c6))
* keep previews within the image budget and aligned on very large panes ([#163](https://github.com/muleyuck/doctty/issues/163)) ([ef62029](https://github.com/muleyuck/doctty/commit/ef6202929651392a836ee5841b07b1ecaabe827e))
* let q quit while a reload waits on a stalled WebKit helper ([#136](https://github.com/muleyuck/doctty/issues/136)) ([9861fa4](https://github.com/muleyuck/doctty/commit/9861fa40e7b8a265b02620487c2e74c7c5d5fc9d)), closes [#130](https://github.com/muleyuck/doctty/issues/130)
* make the Mermaid render cache version-aware, bounded and crash-safe ([#135](https://github.com/muleyuck/doctty/issues/135)) ([771ea10](https://github.com/muleyuck/doctty/commit/771ea10bc4c7f3c9e2751731df0005850ef8486f))
* quit the rich view on Ctrl-C ([#88](https://github.com/muleyuck/doctty/issues/88)) ([9076c1a](https://github.com/muleyuck/doctty/commit/9076c1a4cae57f119d98fa33710832dba4273b89))
* render Mermaid with mermaid-cli 12 and show why a render failed ([#92](https://github.com/muleyuck/doctty/issues/92)) ([1059fba](https://github.com/muleyuck/doctty/commit/1059fbabfcbe92e22c10b2f4ffae5c9a4d691a80))
* report a terminal resize during renderer startup ([#126](https://github.com/muleyuck/doctty/issues/126)) ([0c0897d](https://github.com/muleyuck/doctty/commit/0c0897da68c2d9906ccecca156c153de12aa705b))
* restore raw HTML tags from comrak's HTML nodes, not the page string ([#147](https://github.com/muleyuck/doctty/issues/147)) ([e46f317](https://github.com/muleyuck/doctty/commit/e46f31761906eb210670579a7ea227757ec4fe14))
* scan character references in raw HTML in linear time ([#162](https://github.com/muleyuck/doctty/issues/162)) ([06ca089](https://github.com/muleyuck/doctty/commit/06ca089deb065bd196ec1546c70b5ba9e0e3f5ae))
* ship the license and third-party notices in the release bundle ([#152](https://github.com/muleyuck/doctty/issues/152)) ([02ad848](https://github.com/muleyuck/doctty/commit/02ad8483f30c89a107ce697982a996fb6535034c)), closes [#145](https://github.com/muleyuck/doctty/issues/145)
* size the rich view to the terminal's real cell shape ([#157](https://github.com/muleyuck/doctty/issues/157)) ([98fbb09](https://github.com/muleyuck/doctty/commit/98fbb09c03f6b6233df05de31df4274f2cd084ab))
* stop waiting for a WebKit helper that does not reply ([#91](https://github.com/muleyuck/doctty/issues/91)) ([b02cbbf](https://github.com/muleyuck/doctty/commit/b02cbbf5c46d3922129f1810306c1dbe02d5a1be))
* stop writing temporary HTML next to the previewed Markdown ([#84](https://github.com/muleyuck/doctty/issues/84)) ([69cc169](https://github.com/muleyuck/doctty/commit/69cc16946ad16d889b4f3929e1fe29d7eb20f56a)), closes [#80](https://github.com/muleyuck/doctty/issues/80)
* turn emoji shortcodes such as :smile: into emoji as github.com does ([#155](https://github.com/muleyuck/doctty/issues/155)) ([4b8984c](https://github.com/muleyuck/doctty/commit/4b8984c7cd42d58b7f175f3979787f9c624b3b9a))


### Performance Improvements

* avoid redundant Markdown parsing before launching the rich renderer ([#106](https://github.com/muleyuck/doctty/issues/106)) ([013b300](https://github.com/muleyuck/doctty/commit/013b30088177be15d4628575a6a46f29eca429b9))
* cache the generated theme CSS per theme ([#110](https://github.com/muleyuck/doctty/issues/110)) ([9f5edb7](https://github.com/muleyuck/doctty/commit/9f5edb7054cbba5eeee479379683b6e1bfc3d891)), closes [#96](https://github.com/muleyuck/doctty/issues/96)
* request the DOM outline after the first frame ([#132](https://github.com/muleyuck/doctty/issues/132)) ([6ac963f](https://github.com/muleyuck/doctty/commit/6ac963f09afef90a4ed81ac59194a7a7cdb9e045))
* restore raw HTML tags in linear time ([#103](https://github.com/muleyuck/doctty/issues/103)) ([7e68177](https://github.com/muleyuck/doctty/commit/7e68177f5eae27893df27fb343512d9296e233ed))
* reuse the WebKit helper when reloading the document ([5036b4d](https://github.com/muleyuck/doctty/commit/5036b4d01927ad40365cace3fb1c73e625c044f8))
* serve the bundled font from the WebKit helper instead of embedding it ([#131](https://github.com/muleyuck/doctty/issues/131)) ([3c503fb](https://github.com/muleyuck/doctty/commit/3c503fb897e549b679624bda76d25a2235979b7f))

## [0.3.0](https://github.com/muleyuck/doctty/compare/v0.2.0...v0.3.0) (2026-11-01)


### ⚠ BREAKING CHANGES

* a single g no longer jumps to the top; press gg. The undocumented J and K no longer scroll; use Ctrl-f/Ctrl-b or PageDown/PageUp.

### Features

* use Vim's default keys for paging and jumping to the top ([#61](https://github.com/muleyuck/doctty/issues/61)) ([a5f3fba](https://github.com/muleyuck/doctty/commit/a5f3fbaadc6514cb8f1927737b15c39a692ac60b))


### Bug Fixes

* clear quarantine on the Homebrew cask's own bundle ([#56](https://github.com/muleyuck/doctty/issues/56)) ([e36a2b8](https://github.com/muleyuck/doctty/commit/e36a2b8c8405f558974418e71278e14d30ed1a50))
* keep viewing when Markdown contains U+FFFE or U+FFFF ([#63](https://github.com/muleyuck/doctty/issues/63)) ([a9d9335](https://github.com/muleyuck/doctty/commit/a9d9335f244744a55b32217c9967a10b76f1b098))


### Performance Improvements

* make the low-quality preview match the WebKit tile and stop wasted captures ([#57](https://github.com/muleyuck/doctty/issues/57)) ([bef231b](https://github.com/muleyuck/doctty/commit/bef231b32cbb190b6f6a8fcfe13c4596e47aa6b2))

## [0.2.0](https://github.com/muleyuck/doctty/compare/v0.1.1...v0.2.0) (2026-10-31)


### Features

* detect Kitty graphics support by querying the terminal ([#38](https://github.com/muleyuck/doctty/issues/38)) ([e911849](https://github.com/muleyuck/doctty/commit/e91184975b2138659790cdaf4909c858e13d3215))
* **macos:** integrate precompiled low-CPU Eco renderer ([06f260b](https://github.com/muleyuck/doctty/commit/06f260b998fd2425577ecc191fdcfabba741aaa6))
* **release:** stage verified macOS arm64 ZIP and Cask packaging ([23b5671](https://github.com/muleyuck/doctty/commit/23b567138550598df1e585b927f8319c53883035))
* terminal Markdown viewer for Ghostty/Kitty ([5928197](https://github.com/muleyuck/doctty/commit/5928197bc7e4fe31a0555bf28445c5f10cd7b21a))


### Bug Fixes

* address review follow-ups ([1add054](https://github.com/muleyuck/doctty/commit/1add054a8f619b5205834133d17aa232461868b3))
* describe the TTY requirement in the renderer's non-terminal error ([#46](https://github.com/muleyuck/doctty/issues/46)) ([dfa2588](https://github.com/muleyuck/doctty/commit/dfa258866903b6bf8f73be6b808844ebe8ef5923))
* keep renderer images within Herdr pane limits on wide panes ([#45](https://github.com/muleyuck/doctty/issues/45)) ([a44adf3](https://github.com/muleyuck/doctty/commit/a44adf3a75e89256c286d7773ccb18a528cf9776))
* keep renderer tiles within Herdr's Kitty image limits ([#40](https://github.com/muleyuck/doctty/issues/40)) ([bb13ac8](https://github.com/muleyuck/doctty/commit/bb13ac83727cc7baa90b60c3bdecda777e6149ac))
* **macos:** diagnose possible Gatekeeper block of Swift helper ([278f7a0](https://github.com/muleyuck/doctty/commit/278f7a038e6da00b36ba2feb417aec8c084c1042))
* remove committed node_modules and ignore it ([6addedd](https://github.com/muleyuck/doctty/commit/6addeddf57cb503c43aece9c9c23c56ddffb2e6b))
* remove the renderer's HTML lease when the terminal is closed ([#52](https://github.com/muleyuck/doctty/issues/52)) ([868e2bb](https://github.com/muleyuck/doctty/commit/868e2bbe2c3fdf49ea6752b915a8a6cfba71c25c))
* unify macOS installs on the standard compiled renderer ([f85b3c3](https://github.com/muleyuck/doctty/commit/f85b3c39a9f01cd12a722f6417a9905981057818))


### Performance Improvements

* send renderer tiles as zlib-compressed RGB instead of PNG ([#51](https://github.com/muleyuck/doctty/issues/51)) ([a95347a](https://github.com/muleyuck/doctty/commit/a95347a2bdebc9b63f96f536967dce746687cf65))
* show high-quality renderer tiles while scrolling ([#43](https://github.com/muleyuck/doctty/issues/43)) ([d1b9853](https://github.com/muleyuck/doctty/commit/d1b985305e7ec78ba1ebf0abfbf0f09785c8ada4))
