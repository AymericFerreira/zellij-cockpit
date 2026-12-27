# Changelog

## [1.5.0](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.4.0...v1.5.0) (2026-12-27)


### Features

* **pr:** tag the pane when gh pr create printed no URL ([#79](https://github.com/AymericFerreira/zellij-cockpit/issues/79)) ([1814ca3](https://github.com/AymericFerreira/zellij-cockpit/commit/1814ca37def3d1bd8a1b15b6f575b74ceb3b6468))
* **setup:** remove the old cockpit::attention hooks from settings.json ([#78](https://github.com/AymericFerreira/zellij-cockpit/issues/78)) ([9134096](https://github.com/AymericFerreira/zellij-cockpit/commit/9134096e710f91d70d8c121b06315acbf414425b))
* **tree:** answer question forms, and add the question and answer commands ([#73](https://github.com/AymericFerreira/zellij-cockpit/issues/73)) ([3862c87](https://github.com/AymericFerreira/zellij-cockpit/commit/3862c878712e87030ef044e607540e38d197e987))
* **tree:** show a background shell's title on the state line ([#75](https://github.com/AymericFerreira/zellij-cockpit/issues/75)) ([0b52155](https://github.com/AymericFerreira/zellij-cockpit/commit/0b52155c6553bcba17f44d8c333561c1cca225ba))
* **tree:** show a status file on repo rows and on the bar ([#71](https://github.com/AymericFerreira/zellij-cockpit/issues/71)) ([9df875d](https://github.com/AymericFerreira/zellij-cockpit/commit/9df875da6f6431a1831e0db507b6f77961aac589))
* **tree:** show every open PR of yours, also the ones without a pane ([#74](https://github.com/AymericFerreira/zellij-cockpit/issues/74)) ([288eb36](https://github.com/AymericFerreira/zellij-cockpit/commit/288eb3613c8e66c207c6e70bd053d80c9997c765))


### Bug Fixes

* **bar:** run one helper at a time, so a hung helper cannot pile up ([#76](https://github.com/AymericFerreira/zellij-cockpit/issues/76)) ([cdfd32f](https://github.com/AymericFerreira/zellij-cockpit/commit/cdfd32f54deb9d437210e792b09a1a0304294d65))
* **tree:** group a pane whose folder was removed and made again under its repo ([#77](https://github.com/AymericFerreira/zellij-cockpit/issues/77)) ([09ad787](https://github.com/AymericFerreira/zellij-cockpit/commit/09ad78750d217b47326c2cd07b1ca6c8ab3874fd))

## [1.4.0](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.3.1...v1.4.0) (2026-12-18)


### Features

* **alert:** tell the notify hook when usage gets close to the limit ([#65](https://github.com/AymericFerreira/zellij-cockpit/issues/65)) ([f165be9](https://github.com/AymericFerreira/zellij-cockpit/commit/f165be98f5ca87e445ff103e0857d8cfbb52a156))
* **tree:** open a PR's map page with m ([#63](https://github.com/AymericFerreira/zellij-cockpit/issues/63)) ([b1b5740](https://github.com/AymericFerreira/zellij-cockpit/commit/b1b5740a0490815472b2d88e4c4ab2b38b6351be))


### Bug Fixes

* **tree:** check Write, Edit and plan dialogs, and cut a name rule only beside a panel ([#67](https://github.com/AymericFerreira/zellij-cockpit/issues/67)) ([2a6b359](https://github.com/AymericFerreira/zellij-cockpit/commit/2a6b359f266bc302fdec8019eb9ff2c393e45e3c))
* **tree:** find the question when the session name is under the dialog ([#64](https://github.com/AymericFerreira/zellij-cockpit/issues/64)) ([042be56](https://github.com/AymericFerreira/zellij-cockpit/commit/042be56454de1065dbc07e137145111e2ea4e24e))
* **tree:** take a cut name rule over the prompt only when it reaches the panel ([#68](https://github.com/AymericFerreira/zellij-cockpit/issues/68)) ([0f5d865](https://github.com/AymericFerreira/zellij-cockpit/commit/0f5d865dab1dd27f3fafa7c568e11867c76897ba))

## [1.3.1](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.3.0...v1.3.1) (2026-12-17)


### Bug Fixes

* **autosave:** say why the first save failed, and let uninstall finish ([#59](https://github.com/AymericFerreira/zellij-cockpit/issues/59)) ([7cb3bf5](https://github.com/AymericFerreira/zellij-cockpit/commit/7cb3bf52bfe6da0158ae2ad6d805e12525a4581b))
* **pr:** save the PR tag before renaming the pane ([#62](https://github.com/AymericFerreira/zellij-cockpit/issues/62)) ([c73e0a1](https://github.com/AymericFerreira/zellij-cockpit/commit/c73e0a184286bb3e73afa8858132b7e2f9da4d48))
* **tree:** find the question when the dialog ends with "esc to cancel" ([#60](https://github.com/AymericFerreira/zellij-cockpit/issues/60)) ([4583299](https://github.com/AymericFerreira/zellij-cockpit/commit/45832994020c070b325c34b845e07dd8ac26fbd2))

## [1.3.0](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.2.0...v1.3.0) (2026-12-14)


### Features

* **restart:** save records on a timer and restore the pre-boot one ([#58](https://github.com/AymericFerreira/zellij-cockpit/issues/58)) ([149db34](https://github.com/AymericFerreira/zellij-cockpit/commit/149db341e5c0b0751b62a77227cf7420fea3bd3b))


### Bug Fixes

* **tree:** answer a dialog beside Claude Code's side panel ([#55](https://github.com/AymericFerreira/zellij-cockpit/issues/55)) ([eadb9d9](https://github.com/AymericFerreira/zellij-cockpit/commit/eadb9d9b460de24531f4f7472c7ff092038277e3))

## [1.2.0](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.1.4...v1.2.0) (2026-12-03)


### Features

* **tree:** open the PR ready to merge with O or Alt r ([#50](https://github.com/AymericFerreira/zellij-cockpit/issues/50)) ([0285b68](https://github.com/AymericFerreira/zellij-cockpit/commit/0285b683bb432ec6e7550bac100e5285cd411b33))
* **tree:** show folders under your home with ~ ([#53](https://github.com/AymericFerreira/zellij-cockpit/issues/53)) ([d99190e](https://github.com/AymericFerreira/zellij-cockpit/commit/d99190ed64836873f60fd340568c29deb625121f))


### Bug Fixes

* **bar:** keep the active tab label dark where bold text is bright ([#54](https://github.com/AymericFerreira/zellij-cockpit/issues/54)) ([0eb41bd](https://github.com/AymericFerreira/zellij-cockpit/commit/0eb41bdcb00a881e3e7e2d08cf7217daa32ffcfd))
* make the grey text of the bar and the tree lighter ([#49](https://github.com/AymericFerreira/zellij-cockpit/issues/49)) ([0921978](https://github.com/AymericFerreira/zellij-cockpit/commit/0921978c0739bed907d3286e34b89b2f8e0443ba))
* **theme:** show other panes' frame titles in cyan, not light gray ([#51](https://github.com/AymericFerreira/zellij-cockpit/issues/51)) ([cf092c7](https://github.com/AymericFerreira/zellij-cockpit/commit/cf092c776270f4a51cbd2111ca79900f76fd8103))
* **tree:** answer a dialog taller than the pane ([#48](https://github.com/AymericFerreira/zellij-cockpit/issues/48)) ([485e07c](https://github.com/AymericFerreira/zellij-cockpit/commit/485e07cf3a45fc58bfe27e9b428ca18fcc69af05))

## [1.1.4](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.1.3...v1.1.4) (2026-12-02)


### Bug Fixes

* **pr:** restore the hand-set name also when a tag cannot be saved ([#45](https://github.com/AymericFerreira/zellij-cockpit/issues/45)) ([c9d9b3c](https://github.com/AymericFerreira/zellij-cockpit/commit/c9d9b3c77cc22ca079800758f64e170230dc0283))

## [1.1.3](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.1.2...v1.1.3) (2026-12-02)


### Bug Fixes

* **pr:** give a pane back the name set by hand once its PR is done ([#43](https://github.com/AymericFerreira/zellij-cockpit/issues/43)) ([5850b3b](https://github.com/AymericFerreira/zellij-cockpit/commit/5850b3b41e7dbe9fa7dd8fcaef65e17dd6ae8a52))
* **tree:** say why zellij cannot be read, instead of waiting forever ([#42](https://github.com/AymericFerreira/zellij-cockpit/issues/42)) ([189b367](https://github.com/AymericFerreira/zellij-cockpit/commit/189b367cffca05fdcc9d751785c7647a77752eb7))

## [1.1.2](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.1.1...v1.1.2) (2026-12-02)


### Bug Fixes

* **tree:** keep inner repos out of R, and non-git folders to their own ([#40](https://github.com/AymericFerreira/zellij-cockpit/issues/40)) ([f53559d](https://github.com/AymericFerreira/zellij-cockpit/commit/f53559df7c1c2dce798d216f99cb89954bb51eb4))

## [1.1.1](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.1.0...v1.1.1) (2026-12-02)


### Bug Fixes

* **pr:** send each notify event once per PR, and ignore UNKNOWN merge state ([#37](https://github.com/AymericFerreira/zellij-cockpit/issues/37)) ([ab23346](https://github.com/AymericFerreira/zellij-cockpit/commit/ab233468b3934fab9cadc84c2029928816df83c3))

## [1.1.0](https://github.com/AymericFerreira/zellij-cockpit/compare/v1.0.0...v1.1.0) (2026-12-02)


### Features

* a theme with readable pane titles on dark backgrounds ([#21](https://github.com/AymericFerreira/zellij-cockpit/issues/21)) ([ef3cd8e](https://github.com/AymericFerreira/zellij-cockpit/commit/ef3cd8e1b2f37c28d618235290867fe77a03a0d1))
* **bar:** click a tab to go to it ([#20](https://github.com/AymericFerreira/zellij-cockpit/issues/20)) ([3d8f78a](https://github.com/AymericFerreira/zellij-cockpit/commit/3d8f78a1f88aa6fa0f20e461e5d4d668bfb39628))
* **bar:** show the focused pane's title in the bar ([#17](https://github.com/AymericFerreira/zellij-cockpit/issues/17)) ([66cd350](https://github.com/AymericFerreira/zellij-cockpit/commit/66cd35088e1871eb47a8ab0824c592a433d95fb2))
* cockpit-restart, restart a session and resume its Claude Code tabs ([#15](https://github.com/AymericFerreira/zellij-cockpit/issues/15)) ([9249b26](https://github.com/AymericFerreira/zellij-cockpit/commit/9249b2630221e49b2023a32559bfe3365e4cff70))
* **pr:** run a notify hook when a PR changes ([#30](https://github.com/AymericFerreira/zellij-cockpit/issues/30)) ([56c4297](https://github.com/AymericFerreira/zellij-cockpit/commit/56c4297e4a7c23e221867e86f97f6ada75bd0ed6))
* **pr:** show when a PR is ready to merge ([#14](https://github.com/AymericFerreira/zellij-cockpit/issues/14)) ([a08d986](https://github.com/AymericFerreira/zellij-cockpit/commit/a08d9864cd99a08f5501e2a2b9ebc7dca941e2f1))
* **tree:** --json prints the tree once as JSON for scripts ([#32](https://github.com/AymericFerreira/zellij-cockpit/issues/32)) ([718ddb8](https://github.com/AymericFerreira/zellij-cockpit/commit/718ddb84014ad2791e5a281452d38b4d22d68acd))
* **tree:** / filters the tree ([#26](https://github.com/AymericFerreira/zellij-cockpit/issues/26)) ([9734837](https://github.com/AymericFerreira/zellij-cockpit/commit/9734837ef2159b5e61e3d161b792b566d21abe03))
* **tree:** answer a pane's question from the tree ([#12](https://github.com/AymericFerreira/zellij-cockpit/issues/12)) ([2f884a5](https://github.com/AymericFerreira/zellij-cockpit/commit/2f884a5d9a84566b43ad4383273272c558fb9632))
* **tree:** clickable links, and y copies a PR link ([#16](https://github.com/AymericFerreira/zellij-cockpit/issues/16)) ([0304ca8](https://github.com/AymericFerreira/zellij-cockpit/commit/0304ca80eb8204c7ee4bea7603d5a1b1ec1fdd2e))
* **tree:** fold the panes idle for more than a day ([#13](https://github.com/AymericFerreira/zellij-cockpit/issues/13)) ([8bfa374](https://github.com/AymericFerreira/zellij-cockpit/commit/8bfa374d0a76688524636cfea8099fe7a157d36b))
* **tree:** n starts and R resumes a Claude Code conversation ([#28](https://github.com/AymericFerreira/zellij-cockpit/issues/28)) ([0a370b4](https://github.com/AymericFerreira/zellij-cockpit/commit/0a370b4c3e978028f9b47fb922bb15f6285dfd25))
* **tree:** o opens the PR on the Mac you are attached from ([#24](https://github.com/AymericFerreira/zellij-cockpit/issues/24)) ([02e968b](https://github.com/AymericFerreira/zellij-cockpit/commit/02e968b55ecae86ff6fdf979f0fe8d9d474c68a5))
* **tree:** R lists the conversations of the repo's worktrees too ([#34](https://github.com/AymericFerreira/zellij-cockpit/issues/34)) ([49017fa](https://github.com/AymericFerreira/zellij-cockpit/commit/49017facabe1330df1f9740a6abbd6be5fa4d3f5))
* **tree:** x closes a pane after you confirm ([#27](https://github.com/AymericFerreira/zellij-cockpit/issues/27)) ([fe675f3](https://github.com/AymericFerreira/zellij-cockpit/commit/fe675f316e58bd964ceacfefc5d244b1df14fa6a))


### Bug Fixes

* **bar:** label the rate-limit window by its real length ([#18](https://github.com/AymericFerreira/zellij-cockpit/issues/18)) ([a0ffb7d](https://github.com/AymericFerreira/zellij-cockpit/commit/a0ffb7d4db67d1d907810eac5eb2d11a9ddcda08))
* **pr:** keep up to 40 characters of the pane name, not 24 ([#29](https://github.com/AymericFerreira/zellij-cockpit/issues/29)) ([bdb6d63](https://github.com/AymericFerreira/zellij-cockpit/commit/bdb6d63e41e60b419e5094e5dffd45b155ca154b))
* **test:** call tree::rows the way [#13](https://github.com/AymericFerreira/zellij-cockpit/issues/13) changed it ([#19](https://github.com/AymericFerreira/zellij-cockpit/issues/19)) ([886f74d](https://github.com/AymericFerreira/zellij-cockpit/commit/886f74d42058f5e6154d9f240a98a5cb505b03bc))
* **tree:** answer choices 10 and up from the tree ([#25](https://github.com/AymericFerreira/zellij-cockpit/issues/25)) ([157b8cd](https://github.com/AymericFerreira/zellij-cockpit/commit/157b8cd57dd276d76dadc3e2a8e7aea7dab2eeaa))
