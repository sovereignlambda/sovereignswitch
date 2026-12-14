FORCE:

commit: FORCE lint tests build
	git add -N .
	git add -p
	git commit

prod: FORCE commit
	git push

tests: FORCE
	cargo test --locked

lint: FORCE
	cargo clippy --all-targets --color always  --allow-dirty --allow-staged --fix -- -D warnings -D clippy::pedantic -D clippy::nursery -D clippy::unwrap_used -D clippy::expect_used

fmt-check: FORCE
	cargo fmt --all --check

clippy-check: FORCE
	cargo clippy --all-targets --locked -- -D warnings -D clippy::pedantic -D clippy::nursery -D clippy::unwrap_used -D clippy::expect_used

build: FORCE lint tests
	cargo build

build_release: FORCE lint tests
	cargo build --release

build_static: FORCE lint tests
	cargo build --release --locked --target x86_64-unknown-linux-musl

vendor: FORCE
	cargo vendor --versioned-dirs vendor

vendor-check: FORCE
	cargo vendor --versioned-dirs vendor
	git diff --exit-code -- vendor Cargo.lock .cargo/config.toml
	test -z "$$(git status --porcelain -- vendor)"

advisories: FORCE
	cargo deny check advisories

ci: FORCE fmt-check clippy-check tests vendor-check advisories
