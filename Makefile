.PHONY: help services dev check test fmt psql
help: ## Show targets
	@grep -E '^[a-z-]+:.*## ' Makefile | sed 's/:.*## /\t/'
services: ## Start Postgres and S3 (RustFS) (podman)
	bin/services up
dev: services ## Run server + worker against the local services
	bash -c 'source bin/config && cargo run -p foer-app'
check: ## fmt, clippy, tests (story tests need `make services`)
	bash -c 'source bin/config && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace'
test: ## Tests (integration tests need `make services`)
	bash -c 'source bin/config && cargo test --workspace'
fmt:
	cargo fmt --all
psql: ## psql into the dev database
	bin/services psql
