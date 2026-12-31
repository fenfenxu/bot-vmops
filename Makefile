PYTHON ?= python3
.PHONY: help doctor verify verify-app verify-refs test-tools test-skills test-cli build deps site site-deploy pre-release clean e2e
help:
	@$(PYTHON) scripts/verify.py --help
doctor:
	@$(PYTHON) scripts/verify.py doctor
verify:
	@$(PYTHON) scripts/verify.py verify
verify-app:
	@$(PYTHON) scripts/verify.py verify --require-app
verify-refs:
	@$(PYTHON) scripts/verify.py refs
test-tools:
	@$(PYTHON) -B -m unittest discover -s tests -v
# 用法技能对照：解析 skills/bot-vm-ops 与钉住的 review-pack 文本，
# 在临时目录启动隔离 serve。不使用 /workspace/bot-vm-ops/data，也不占用 9876。
# 需要本机 curl（review-pack 技能的命令就是 curl）。已有 web/dist 时不联网。
test-skills:
	@test -f web/dist/index.html || { npm --prefix web ci && npm --prefix web run build; }
	sh scripts/cargo.sh test --offline --locked --test skill_bot_vm_ops --test skill_review_pack
# CLI behavioral tests only. verify-app also runs them via cargo test.
test-cli:
	sh scripts/cargo.sh test --offline --locked --test cli_surface --test cli_offline --test cli_session
build:
	@$(PYTHON) scripts/verify.py build
deps:
	@$(PYTHON) scripts/verify.py deps
# 对外产品站（与 web/ 控制台分离）。输出 site/dist/；changelog 由 CHANGELOG.md 生成。
site:
	@$(PYTHON) scripts/build_site.py
# 构建并部署到 Cloudflare Workers（自定义域在 site/wrangler.jsonc 中按需配置）。需要 CLOUDFLARE_API_TOKEN 与 CLOUDFLARE_ACCOUNT_ID。
site-deploy: site
	@test -n "$$CLOUDFLARE_API_TOKEN" || { echo "CLOUDFLARE_API_TOKEN is required" >&2; exit 2; }
	@test -n "$$CLOUDFLARE_ACCOUNT_ID" || { echo "CLOUDFLARE_ACCOUNT_ID is required" >&2; exit 2; }
	cd site && npm ci && npx wrangler deploy
# 发布前预检：版本一致性、工作区清洁、上游同步、verify-app、可选 Linux check。
# 用法：make pre-release VERSION=0.3.3
pre-release:
	@test -n "$(VERSION)" || { echo "usage: make pre-release VERSION=X.Y.Z" >&2; exit 2; }
	@$(PYTHON) scripts/pre_release.py $(VERSION)

# 删除本地产物与验证证据：Rust/前端构建产物、本地缓存与数据目录、根目录 artifact 解压目录，
# 以及本地运行 verify/monitor/distribution/browser/e2e 产生的报告。不影响 .artifacts/github/ 下刻意下载留档的 CI 证据。
clean:
	rm -rf target web/dist web/node_modules site/dist .cache data \
		verification-evidence-* \
		.artifacts/verify .artifacts/monitor .artifacts/distribution .artifacts/browser .artifacts/e2e

# 真实二进制 + 无头 Chromium。构建前端与 target/e2e release，再跑 web/e2e。
e2e:
	node scripts/e2e.mjs

# Local development with hot reload
# Usage: make dev        (starts both frontend + backend watch)
#        make dev-web    (frontend only, Vite dev server)
#        make dev-rs     (backend only, cargo-watch auto-restart)
#        make dev DEV_FILE_ROOT=/path/to/dir  (override the file-manager root)
DEV_FILE_ROOT ?= $(CURDIR)
.PHONY: dev dev-web dev-rs
dev-web:
	cd web && npm run dev
dev-rs:
	sh scripts/cargo.sh watch -x 'run -- serve --bind 127.0.0.1:9876 --web-origin http://127.0.0.1:5173 --file-root $(DEV_FILE_ROOT)'
dev:
	$(MAKE) -j2 dev-web dev-rs
