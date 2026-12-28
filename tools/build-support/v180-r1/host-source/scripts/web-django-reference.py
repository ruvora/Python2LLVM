#!/usr/bin/env python3
"""Run the real Django reference app; this is CPython evidence, never native support.

Use the interpreter installed from the web compatibility lock. Each invocation
gets fresh database files. The generated-migration experiment changes a copy of
the app and records the boundary where an AOT deployment would need rebuilding.
"""
from __future__ import annotations

import argparse
import asyncio
import hashlib
import importlib.metadata
import io
import json
import os
from pathlib import Path
import platform
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import traceback
import urllib.request


ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "compat/web/apps/django_reference"
sys.dont_write_bytecode = True


def require(condition, message):
    if not condition:
        raise AssertionError(message)


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def activate(app, database):
    sys.path.insert(0, str(app))
    os.environ["DJANGO_SETTINGS_MODULE"] = "reference_project.settings"
    os.environ["PYRUSTC_DJANGO_DATABASE"] = str(database)
    os.environ["PYRUSTC_DJANGO_STATIC"] = str(database.parent / "staticfiles")


def process(arguments, *, app=APP, database, timeout=60):
    environment = os.environ.copy()
    environment.update(
        DJANGO_SETTINGS_MODULE="reference_project.settings",
        PYRUSTC_DJANGO_DATABASE=str(database),
        PYRUSTC_DJANGO_STATIC=str(database.parent / "staticfiles"),
        PYTHONPATH=str(app),
        PYTHONDONTWRITEBYTECODE="1",
    )
    result = subprocess.run(
        [sys.executable, *map(str, arguments)],
        cwd=app,
        env=environment,
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=timeout,
    )
    require(result.returncode == 0, f"subprocess failed: {arguments}\n{result.stdout}\n{result.stderr}")
    return {"stdout": result.stdout.replace("\r\n", "\n"), "stderr": result.stderr.replace("\r\n", "\n")}


def child_persistence(arguments):
    activate(Path(arguments.app), Path(arguments.database))
    import django

    django.setup()
    from articles.models import Article

    article = Article.objects.get(slug=arguments.slug)
    print(json.dumps({"slug": article.slug, "title": article.title, "views": article.views}, sort_keys=True))


def run_reference(arguments, evidence, work):
    import django

    require(platform.python_implementation() == "CPython", "the reference must use CPython")
    require(sys.version_info[:2] == (3, 14), "the locked reference semantic version must be Python 3.14")
    require(django.get_version() == arguments.expected_django, f"Django version differs from requested lock: {django.get_version()}")
    database = work / "reference.sqlite3"
    activate(APP, database)
    django.setup()
    from articles.lifecycle import events as startup_events
    from articles.models import Article
    from articles.signals import events as signal_events
    from django.apps import apps
    from django.contrib.auth import get_user_model
    from django.core.management import call_command
    from django.db import IntegrityError, connection, connections, transaction
    from django.db.models import F, Q
    from django.test import Client
    from django.test.utils import CaptureQueriesContext
    from django.urls import resolve, reverse

    evidence["environment"] = {
        "implementation": platform.python_implementation(),
        "python": platform.python_version(),
        "executable": str(Path(sys.executable).resolve()),
        "platform": platform.platform(),
        "packages": {name: importlib.metadata.version(name) for name in ("Django", "asgiref", "sqlparse")},
        "sqlite_library": sqlite3.sqlite_version,
        "database": str(database),
    }
    checks = evidence["checks"]

    def probe(name, function):
        try:
            details = function()
        except Exception as error:
            checks.append({"id": name, "status": "failed", "error": str(error), "traceback": traceback.format_exc()})
            raise
        checks.append({"id": name, "status": "passed", "details": details})

    def bootstrap():
        require(startup_events == ["app_config_import", "models_import", "ready"], f"wrong startup order: {startup_events}")
        require(apps.ready and apps.get_model("articles", "Article") is Article, "model registry identity differs")
        require(type(Article).__name__ == "ModelBase", "model was not constructed by Django ModelBase")
        require(Article._meta.get_field("author").remote_field.model is get_user_model(), "deferred auth relationship unresolved")
        return {"events": startup_events[:], "model_metaclass": type(Article).__name__, "fields": [field.name for field in Article._meta.fields]}

    probe("settings_registry_metaclass", bootstrap)

    def migrations():
        output = io.StringIO()
        call_command("migrate", interactive=False, verbosity=1, stdout=output)
        seed = Article.objects.get(slug="historical-seed")
        require(seed.body == "Created by RunPython", "data migration did not persist")
        call_command("migrate", "articles", "0001", interactive=False, verbosity=0)
        require(not Article.objects.filter(slug="historical-seed").exists(), "reverse RunPython did not remove seed")
        call_command("migrate", "articles", interactive=False, verbosity=0)
        require(Article.objects.filter(slug="historical-seed").count() == 1, "forward historical RunPython did not reapply")
        call_command("migrate", interactive=False, verbosity=0)
        with connection.cursor() as cursor:
            cursor.execute("SELECT name FROM django_migrations WHERE app = %s ORDER BY name", ["articles"])
            names = [row[0] for row in cursor.fetchall()]
        require(names == ["0001_initial", "0002_seed_article"], f"migration journal differs: {names}")
        return {"applied": names, "historical_custom_method_absent_asserted_by_migration": True, "reversible_seed": True, "output": output.getvalue()}

    probe("migrations_historical_runpython_reverse_idempotence", migrations)
    User = get_user_model()
    writer = User.objects.create_user(username="writer", password="reference-password")
    administrator = User.objects.create_superuser(username="administrator", email="admin@example.test", password="reference-admin-password")
    restricted = User.objects.create_user(username="restricted", password="reference-restricted-password", is_staff=True)

    def orm():
        article = Article.objects.create(slug="persistent", title="<script>persisted</script>", body="Unicode 한글\u0000body", author=writer, views=3)
        signal_start = len(signal_events)
        with CaptureQueriesContext(connection) as captured:
            query = Article.objects.filter(Q(views__gte=1) & Q(author__username="writer")).order_by("id")
            require(len(captured) == 0, "QuerySet construction eagerly queried")
            rows = list(query)
            require(len(captured) == 1, "first QuerySet evaluation was not one SQL query")
            require(list(query) == rows and len(captured) == 1, "QuerySet result cache did not suppress the second SQL query")
        require([item.slug for item in rows] == ["persistent"], "relationship filter result differs")
        with CaptureQueriesContext(connection) as related_queries:
            related = Article.objects.select_related("author").get(pk=article.pk)
            require(related.author.username == "writer", "select_related value differs")
        require(len(related_queries) == 1, "select_related caused an extra relation query")
        with CaptureQueriesContext(connection) as prefetch_queries:
            author = User.objects.filter(pk=writer.pk).prefetch_related("reference_articles").get()
            require([item.slug for item in author.reference_articles.all()] == ["persistent"], "reverse relation differs")
        require(len(prefetch_queries) == 2, "prefetch query count differs")
        Article.objects.filter(pk=article.pk).update(views=F("views") + 4)
        article.refresh_from_db()
        require(article.views == 7 and article.body == "Unicode 한글\u0000body", "F update or Unicode/NUL persistence differs")
        article.title = "<script>persisted</script>"
        article.save()
        require(len(signal_events) == signal_start + 1 and signal_events[-1]["created"] is False, "post_save receiver did not run")
        with connection.cursor() as cursor:
            cursor.execute("SELECT views FROM articles_article WHERE slug = %s", ["persistent"])
            require(cursor.fetchone() == (7,), "parameterized raw SQL differs")
        return {"lazy_construct_queries": 0, "evaluate_then_cache_queries": 1, "select_related_queries": 1, "prefetch_related_queries": 2, "persisted_views": article.views, "post_save": signal_events[-1]}

    probe("orm_lazy_cache_relations_f_raw_signal", orm)

    def transactions():
        callbacks = []
        with transaction.atomic():
            Article.objects.create(slug="committed", title="Committed")
            transaction.on_commit(lambda: callbacks.append("outer"))
            try:
                with transaction.atomic():
                    Article.objects.create(slug="savepoint-rollback", title="Rollback")
                    transaction.on_commit(lambda: callbacks.append("inner"))
                    raise ValueError("rollback savepoint")
            except ValueError:
                pass
            require(callbacks == [], "on_commit callback ran before commit")
        require(callbacks == ["outer"], "rolled-back callback ran or committed callback disappeared")
        require(not Article.objects.filter(slug="savepoint-rollback").exists(), "savepoint rollback did not undo insert")
        try:
            with transaction.atomic():
                Article.objects.create(slug="outer-rollback", title="Rollback")
                raise RuntimeError("rollback outer")
        except RuntimeError:
            pass
        require(not Article.objects.filter(slug="outer-rollback").exists(), "outer rollback did not undo insert")
        try:
            with transaction.atomic():
                Article.objects.create(slug="persistent", title="Duplicate")
        except IntegrityError:
            pass
        else:
            raise AssertionError("unique constraint did not raise IntegrityError")
        require(Article.objects.filter(slug="persistent").count() == 1, "constraint failure corrupted rows")
        return {"on_commit": callbacks, "nested_rollback": True, "outer_rollback": True, "constraint_error": "IntegrityError"}

    probe("atomic_savepoint_on_commit_error_recovery", transactions)
    browser = Client(enforce_csrf_checks=True)

    def forms_csrf():
        page = browser.get(reverse("article_page"))
        require(page.status_code == 200 and b"&lt;script&gt;persisted&lt;/script&gt;" in page.content, "DTL inheritance/escaping failed")
        require(b"<script>persisted</script>" not in page.content, "template output was not escaped")
        form = browser.get(reverse("article_form"))
        require(form.status_code == 200 and b"csrfmiddlewaretoken" in form.content, "form CSRF token absent")
        denied = browser.post(reverse("article_form"), {"slug": "csrf-denied", "title": "Denied"})
        require(denied.status_code == 403 and not Article.objects.filter(slug="csrf-denied").exists(), "missing CSRF token accepted")
        token = browser.cookies["csrftoken"].value
        invalid = browser.post(reverse("article_form"), {"slug": "invalid-form", "title": "", "csrfmiddlewaretoken": token})
        require(invalid.status_code == 200 and b"This field is required" in invalid.content, "invalid form was not rendered")
        saved = browser.post(reverse("article_form"), {"slug": "form-created", "title": "From form", "body": "body", "csrfmiddlewaretoken": token})
        require(saved.status_code == 302 and Article.objects.filter(slug="form-created").exists(), "valid form was not persisted")
        return {"template_escape": True, "csrf_missing": denied.status_code, "invalid_form": invalid.status_code, "valid_form": saved.status_code}

    probe("dtl_inheritance_forms_csrf", forms_csrf)

    def auth_sessions():
        browser.get("/accounts/login/")
        token = browser.cookies["csrftoken"].value
        login = browser.post("/accounts/login/", {"username": "writer", "password": "reference-password", "csrfmiddlewaretoken": token})
        require(login.status_code == 302, "real login view rejected valid password")
        token = browser.cookies["csrftoken"].value
        first = browser.post(reverse("session_visit"), HTTP_X_CSRFTOKEN=token)
        second = browser.post(reverse("session_visit"), HTTP_X_CSRFTOKEN=token)
        require(first.json() == {"visits": 1, "authenticated": True} and second.json()["visits"] == 2, "session/auth middleware state differs")
        other = Client(enforce_csrf_checks=True)
        other.get(reverse("article_form"))
        isolated = other.post(reverse("session_visit"), HTTP_X_CSRFTOKEN=other.cookies["csrftoken"].value)
        require(isolated.json() == {"visits": 1, "authenticated": False}, "visitor sessions leaked")
        require(writer.check_password("reference-password") and not writer.check_password("incorrect"), "password hashing comparison failed")
        from django.contrib.sessions.models import Session

        require(Session.objects.filter(session_key=browser.cookies["sessionid"].value).exists(), "session was not persisted in the real database")
        return {"login_status": login.status_code, "visits": [1, 2], "separate_visitor": isolated.json(), "database_session": True, "password_backend": writer.password.split("$", 1)[0]}

    probe("real_login_password_sessions_isolation", auth_sessions)

    def api_crud():
        token = browser.cookies["csrftoken"].value
        header = {"HTTP_X_CSRFTOKEN": token}
        created = browser.post(reverse("article_collection"), json.dumps({"slug": "api-created", "title": "API title", "body": "binary-safe text", "published": True}), content_type="application/json", **header)
        require(created.status_code == 201 and created.json()["author_id"] == writer.pk, "API create failed")
        pk = created.json()["id"]
        path = reverse("article_detail", kwargs={"pk": pk})
        require(resolve(path).kwargs["pk"] == pk and browser.get(path).json()["title"] == "API title", "URL converter/reverse or retrieve failed")
        updated = browser.patch(path, json.dumps({"title": "Updated title"}), content_type="application/json", **header)
        require(updated.status_code == 200 and updated.json()["title"] == "Updated title", "PATCH failed")
        invalid = browser.post(reverse("article_collection"), json.dumps({"slug": "bad", "title": ""}), content_type="application/json", **header)
        require(invalid.status_code == 422 and "title" in invalid.json()["errors"], "API validation failure changed")
        malformed = browser.post(reverse("article_collection"), "{", content_type="application/json", **header)
        require(malformed.status_code == 400, "malformed JSON failure changed")
        deleted = browser.delete(path, **header)
        missing = browser.get(path)
        method = browser.put(reverse("article_collection"), "", content_type="application/json", **header)
        require(deleted.status_code == 200 and not Article.objects.filter(pk=pk).exists() and missing.status_code == 404 and method.status_code == 405, "delete/404/405 semantics differ")
        expected_trace = "outer-before,inner-before,view,inner-after,outer-after"
        require(created["X-Reference-Trace"] == expected_trace, "middleware nesting order differs")
        return {"statuses": [created.status_code, updated.status_code, invalid.status_code, malformed.status_code, deleted.status_code, missing.status_code, method.status_code], "trace": expected_trace}

    probe("http_article_crud_reverse_validation_middleware", api_crud)

    def admin():
        admin_browser = Client(enforce_csrf_checks=True)
        admin_browser.get(reverse("admin:login"))
        token = admin_browser.cookies["csrftoken"].value
        logged = admin_browser.post(reverse("admin:login"), {"username": administrator.username, "password": "reference-admin-password", "csrfmiddlewaretoken": token, "next": "/admin/"})
        require(logged.status_code == 302, "admin login failed")
        listing = admin_browser.get(reverse("admin:articles_article_changelist"), {"q": "persisted"})
        require(listing.status_code == 200 and b"persistent" in listing.content, "admin list/search failed")
        token = admin_browser.cookies["csrftoken"].value
        payload = {"slug": "admin-created", "title": "Admin created", "body": "body", "views": "0", "published": "on", "author": str(writer.pk), "csrfmiddlewaretoken": token, "_save": "Save"}
        added = admin_browser.post(reverse("admin:articles_article_add"), payload)
        require(added.status_code == 302 and Article.objects.filter(slug="admin-created").exists(), "admin add did not persist")
        article = Article.objects.get(slug="admin-created")
        payload["title"] = "Admin changed"
        changed = admin_browser.post(reverse("admin:articles_article_change", args=[article.pk]), payload)
        article.refresh_from_db()
        require(changed.status_code == 302 and article.title == "Admin changed", "admin change failed")
        removed = admin_browser.post(reverse("admin:articles_article_delete", args=[article.pk]), {"post": "yes", "csrfmiddlewaretoken": token})
        require(removed.status_code == 302 and not Article.objects.filter(pk=article.pk).exists(), "admin delete failed")
        denied_browser = Client()
        denied_browser.force_login(restricted)
        denied = denied_browser.get(reverse("admin:articles_article_changelist"))
        require(denied.status_code == 403, "staff without model permissions reached the admin model page")
        return {"login": logged.status_code, "list_search": listing.status_code, "add_change_delete": [added.status_code, changed.status_code, removed.status_code], "permission_denied": denied.status_code}

    probe("admin_real_login_search_crud_permissions", admin)

    def management():
        check_output = io.StringIO()
        call_command("check", stdout=check_output)
        drift = process([APP / "manage.py", "makemigrations", "articles", "--check", "--dry-run"], database=database)
        command = process([APP / "manage.py", "article_count"], database=database)
        reported = json.loads(command["stdout"])
        require(reported["count"] == Article.objects.count() and "persistent" in reported["slugs"], "custom management command used the wrong database")
        return {"check": check_output.getvalue(), "migration_drift": drift, "custom_command": reported}

    probe("management_checks_schema_drift_custom_command", management)

    def persistence():
        connections.close_all()
        child = process([Path(__file__).resolve(), "--child-persistence", "--app", APP, "--database", database, "--slug", "persistent"], database=database)
        observed = json.loads(child["stdout"])
        require(observed == {"slug": "persistent", "title": "<script>persisted</script>", "views": 7}, "fresh process persistence differs")
        with sqlite3.connect(database) as raw:
            row = raw.execute("SELECT slug, views FROM articles_article WHERE slug = ?", ["persistent"]).fetchone()
        require(row == ("persistent", 7), "independent sqlite3 connection did not observe persisted ORM data")
        return {"fresh_process": observed, "independent_sqlite_row": row}

    probe("sqlite_restart_and_independent_connection", persistence)

    def wsgi():
        from reference_project.wsgi import application
        from wsgiref.util import setup_testing_defaults

        environ = {}
        setup_testing_defaults(environ)
        environ.update(PATH_INFO="/health/", HTTP_HOST="localhost", **{"wsgi.input": io.BytesIO(b"")})
        captured = {}
        written = []

        def start_response(status, headers, exc_info=None):
            require(exc_info is None, "unexpected WSGI error recovery")
            captured.update(status=status, headers=headers)
            return written.append

        response = application(environ, start_response)
        try:
            chunks = written + list(response)
        finally:
            response.close()
        require(captured["status"] == "200 OK" and all(isinstance(chunk, bytes) for chunk in chunks), "WSGI status/bytes mismatch")
        body = b"".join(chunks)
        require(json.loads(body) == {"ok": True, "framework": "django"}, "WSGI response differs")
        return {"status": captured["status"], "headers": captured["headers"], "body": body.decode(), "iterable_close_called": True}

    probe("original_wsgi_callable_protocol", wsgi)

    def asgi():
        from reference_project.asgi import application

        async def exchange():
            incoming = asyncio.Queue()
            await incoming.put({"type": "http.request", "body": b"", "more_body": False})
            outgoing = []

            async def send(event):
                outgoing.append(event)

            scope = {"type": "http", "asgi": {"version": "3.0", "spec_version": "2.4"}, "http_version": "1.1", "method": "GET", "scheme": "http", "path": "/health/", "raw_path": b"/health/", "query_string": b"", "root_path": "", "headers": [(b"host", b"localhost")], "server": ("localhost", 80), "client": ("127.0.0.1", 12345)}
            await asyncio.wait_for(application(scope, incoming.get, send), timeout=10)
            return outgoing

        outgoing = asyncio.run(exchange())
        starts = [event for event in outgoing if event["type"] == "http.response.start"]
        bodies = [event for event in outgoing if event["type"] == "http.response.body"]
        require(len(starts) == 1 and starts[0]["status"] == 200 and bodies and not bodies[-1].get("more_body", False), "ASGI event framing differs")
        body = b"".join(event.get("body", b"") for event in bodies)
        require(json.loads(body) == {"ok": True, "framework": "django"}, "ASGI response differs")
        return {"status": starts[0]["status"], "event_types": [event["type"] for event in outgoing], "body": body.decode(), "transport": "direct ASGI protocol harness; not a socket test"}

    probe("original_asgi_callable_protocol", asgi)

    def loopback():
        from reference_project.wsgi import application
        from wsgiref.simple_server import WSGIRequestHandler, make_server

        class QuietHandler(WSGIRequestHandler):
            def log_message(self, format, *args):
                pass

        server = make_server("127.0.0.1", 0, application, handler_class=QuietHandler)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{server.server_port}/health/", timeout=10) as response:
                status = response.status
                body = json.load(response)
            require(status == 200 and body == {"ok": True, "framework": "django"}, "actual loopback HTTP differs")
        finally:
            server.shutdown()
            server.server_close()
            worker.join(timeout=10)
        require(not worker.is_alive(), "reference WSGI server did not stop")
        return {"status": status, "body": body, "transport": "real loopback HTTP, CPython wsgiref reference only", "stopped": True}

    probe("reference_wsgi_real_loopback_and_shutdown", loopback)

    def migration_generation():
        copied_app = work / "migration-generation-app"
        shutil.copytree(APP, copied_app, ignore=shutil.ignore_patterns("__pycache__", "*.pyc", "*.sqlite3", "staticfiles"))
        migrated_database = work / "generated.sqlite3"
        process([copied_app / "manage.py", "migrate", "--noinput"], app=copied_app, database=migrated_database)
        with sqlite3.connect(migrated_database) as raw:
            require(raw.execute("SELECT title FROM articles_article WHERE slug = ?", ["historical-seed"]).fetchone() == ("Historical migration",), "existing schema fixture was not migrated")
        copied_models = copied_app / "articles/models.py"
        content = copied_models.read_text(encoding="utf-8")
        marker = "    slug = models.SlugField(unique=True)"
        require(content.count(marker) == 1, "migration experiment marker is ambiguous")
        copied_models.write_text(content.replace(marker, marker + "\n    revision = models.IntegerField(default=0)"), encoding="utf-8")
        generated = process([copied_app / "manage.py", "makemigrations", "articles", "--name", "reference_generated"], app=copied_app, database=migrated_database)
        migration = copied_app / "articles/migrations/0003_reference_generated.py"
        require(migration.is_file() and "AddField" in migration.read_text(encoding="utf-8"), "makemigrations did not generate real Python migration source")
        applied = process([copied_app / "manage.py", "migrate", "--noinput"], app=copied_app, database=migrated_database)
        with sqlite3.connect(migrated_database) as raw:
            columns = [row[1] for row in raw.execute("PRAGMA table_info(articles_article)")]
            row = raw.execute("SELECT revision FROM articles_article WHERE slug = ?", ["historical-seed"]).fetchone()
        require("revision" in columns and row == (0,), "generated migration did not alter the actual SQLite schema")
        return {"generated_source": str(migration), "sha256": sha256(migration), "schema_column": "revision", "historical_row_revision": row[0], "existing_database_upgraded": True, "generation": generated, "application": applied, "aot_requires_rebuild_after_new_python_source": True, "native_execution_tested": False}

    probe("makemigrations_new_python_source_boundary", migration_generation)
    connections.close_all()
    evidence["database_sha256"] = sha256(database)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "target/web-compat/django-reference.json")
    parser.add_argument("--work-dir", type=Path, default=ROOT / "target/web-compat/django-reference")
    parser.add_argument("--expected-django", default="6.1.4")
    parser.add_argument("--child-persistence", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--app", type=Path, default=APP, help=argparse.SUPPRESS)
    parser.add_argument("--database", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--slug", help=argparse.SUPPRESS)
    arguments = parser.parse_args()
    if arguments.child_persistence:
        child_persistence(arguments)
        return 0
    arguments.work_dir.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="run-", dir=arguments.work_dir)).resolve()
    source_files = {str(path.relative_to(APP)).replace("\\", "/"): sha256(path) for path in sorted(APP.rglob("*")) if path.is_file() and path.suffix in (".py", ".html", ".md")}
    evidence = {
        "schema": 1,
        "kind": "cpython-django-reference",
        "framework_target": arguments.expected_django,
        "native_support_demonstrated": False,
        "not_covered": ["native compiler or runtime", "PostgreSQL and other database backends", "ASGI socket server", "streaming/disconnect cancellation", "production deployment", "Jinja2 and runtime Python code generation", "complete Django upstream test suite"],
        "work_directory": str(work),
        "app_source_hashes": source_files,
        "runner_sha256": sha256(Path(__file__)),
        "checks": [],
        "status": "running",
    }
    exit_code = 0
    try:
        run_reference(arguments, evidence, work)
        changed = [name for name, expected in source_files.items() if sha256(APP / name) != expected]
        require(not changed, f"reference source was modified: {changed}")
        evidence["status"] = "passed"
    except Exception as error:
        evidence.update(status="failed", error=str(error), traceback=traceback.format_exc())
        exit_code = 1
    arguments.output.parent.mkdir(parents=True, exist_ok=True)
    arguments.output.write_text(json.dumps(evidence, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps({"status": evidence["status"], "passed": sum(item["status"] == "passed" for item in evidence["checks"]), "output": str(arguments.output), "work_directory": str(work), "native_support_demonstrated": False}, ensure_ascii=False))
    if exit_code:
        print(evidence["error"], file=sys.stderr)
    return exit_code


if __name__ == "__main__":
    raise SystemExit(main())
