.PHONY: up down check check-core check-analyzer check-web dev eval

SET ?= dev
RUNS ?= 3

up:
	docker compose up -d

down:
	docker compose down

check: check-core check-analyzer check-web

check-core:
	cargo clippy --manifest-path core/Cargo.toml --all-targets -- -D warnings
	cargo test --manifest-path core/Cargo.toml --all-targets

check-analyzer:
	cd analyzer && .venv/bin/ruff check src tests
	cd analyzer && .venv/bin/mypy src tests
	cd analyzer && .venv/bin/pytest

check-web:
	cd web && npm run typecheck && npm run build

dev:
	@echo "Start Postgres (make up), analyzer (uvicorn analyzer.app:app --port 8001), core (cargo run --manifest-path core/Cargo.toml -- api), and web (cd web && npm run dev)."

eval:
	@echo "Eval harness is implemented in M1 (SET=$(SET) RUNS=$(RUNS))."
