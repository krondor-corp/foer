.PHONY: help services dev clean check test fmt psql
help: ## Show targets
	@grep -E '^[a-z-]+:.*## ' Makefile | sed 's/:.*## /\t/'
services: ## Start Postgres and S3 (RustFS) (podman)
	bin/services up
dev: ## Services, server + worker on :45050, and the example folder in .dev/blog, synced and watched
	bin/dev
clean: ## Remove the dev containers, their data and .dev: the next `make dev` starts from nothing
	bin/services clean
check: ## fmt, clippy, tests (story tests need `make services`)
	bash -c 'source bin/config && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace'
test: ## Tests (integration tests need `make services`)
	bash -c 'source bin/config && cargo test --workspace'
fmt:
	cargo fmt --all
psql: ## psql into the dev database
	bin/services psql
