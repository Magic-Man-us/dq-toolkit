"""Extract docstrings and API signatures from a Python package.

Usage: python extract_docstrings.py <module_name> <site_id> <base_url>
Output: JSON array of DocRecord objects to stdout.
"""
import importlib, inspect, json, os, sys, pkgutil
from typing import NoReturn

pkg_name = sys.argv[1]
site_id = sys.argv[2]
base_url = sys.argv[3]

# Packages can print banners/warnings to STDOUT on import (e.g. fastapi's
# 'install "fastapi[standard]"' notice). That corrupts our JSON output, so route
# all stdout during import + extraction to stderr; `emit()` restores the real
# stdout and writes ONLY the JSON there.
_real_stdout = sys.stdout
sys.stdout = sys.stderr


def emit(payload) -> NoReturn:
    sys.stdout = _real_stdout
    print(json.dumps(payload))
    sys.exit(0)


# Install root (parent of the top package dir); set after import. Used to turn an
# object's source file into a repo-relative path for a resolvable GitHub-blob URL.
src_root = ""


def record_url(obj, module_name, qualname):
    # Prefer the object's real source location → a resolvable citation
    # (e.g. github.com/<owner>/<repo>/blob/<branch>/<pkg>/<file>.py#L<line>),
    # since the doc site's per-symbol URL scheme isn't predictable from inspect.
    if base_url and base_url.startswith("http") and src_root:
        try:
            f = inspect.getsourcefile(obj)
            if f:
                rel = os.path.relpath(f, src_root).replace(os.sep, "/")
                if not rel.startswith(".."):
                    line = inspect.getsourcelines(obj)[1]
                    return f"{base_url}/{rel}#L{line}" if line else f"{base_url}/{rel}"
        except (OSError, TypeError):
            pass
    if base_url:
        return f"{base_url}/{module_name}/#{qualname}"
    return f"https://docs.python.org/3/library/{module_name}.html#{qualname}"


records = []


def extract_from_obj(obj, module_name, prefix=""):
    qualname = f"{prefix}.{obj.__name__}" if prefix else obj.__name__
    doc = inspect.getdoc(obj) or ""

    if not doc and not (inspect.isclass(obj) or inspect.ismodule(obj)):
        return

    sig = ""
    if callable(obj):
        try:
            sig = str(inspect.signature(obj))
        except (ValueError, TypeError):
            pass

    title = qualname
    if sig and not inspect.isclass(obj) and not inspect.ismodule(obj):
        title = f"{qualname}{sig}"

    md_text = doc
    if sig and inspect.isclass(obj):
        md_text = f"```python\nclass {qualname}{sig}\n```\n\n{doc}"
    elif sig:
        md_text = f"```python\n{qualname}{sig}\n```\n\n{doc}"

    if len(md_text.strip()) > 10:
        records.append({
            "title": title,
            "anchor": qualname.lower().replace(".", "-"),
            "heading_level": 2 if "." in qualname else 1,
            "md_text": md_text,
            "url": record_url(obj, module_name, qualname),
            "page": f"docs/{module_name}",
            "source_site": site_id,
        })

    if inspect.isclass(obj):
        for member_name, member in inspect.getmembers(obj):
            if member_name.startswith("_") and member_name != "__init__":
                continue
            if isinstance(member, property):
                doc = inspect.getdoc(member) or ""
                if doc and len(doc.strip()) > 10:
                    records.append({
                        "title": f"{qualname}.{member_name}",
                        "anchor": f"{qualname}.{member_name}".lower().replace(".", "-"),
                        "heading_level": 3,
                        "md_text": f"*property* `{qualname}.{member_name}`\n\n{doc}",
                        "url": record_url(member, module_name, f"{qualname}.{member_name}"),
                        "page": f"docs/{module_name}",
                        "source_site": site_id,
                    })
            elif inspect.isfunction(member) or inspect.ismethod(member):
                extract_from_obj(member, module_name, prefix=qualname)


def process_module(mod, module_name):
    doc = inspect.getdoc(mod) or ""
    if doc and len(doc) > 10:
        records.append({
            "title": module_name,
            "anchor": module_name.lower().replace(".", "-"),
            "heading_level": 1,
            "md_text": doc,
            "url": record_url(mod, module_name, module_name),
            "page": f"docs/{module_name}",
            "source_site": site_id,
        })

    for attr_name in sorted(dir(mod)):
        if attr_name.startswith("_"):
            continue
        try:
            obj = getattr(mod, attr_name)
        except Exception:
            continue

        obj_module = getattr(obj, "__module__", None)
        if obj_module and not obj_module.startswith(pkg_name):
            continue

        if inspect.isclass(obj) or inspect.isfunction(obj):
            extract_from_obj(obj, module_name)


try:
    mod = importlib.import_module(pkg_name)
except ImportError:
    alt = pkg_name.replace("-", "_")
    try:
        mod = importlib.import_module(alt)
        pkg_name = alt
    except ImportError:
        emit([])

# parent of the top package dir (e.g. .../site-packages) — source files are made
# relative to it so a github-blob base_url yields <pkg>/<file>.py#L<line>.
src_root = os.path.dirname(os.path.dirname(getattr(mod, "__file__", "") or ""))

process_module(mod, pkg_name)

if hasattr(mod, "__path__"):
    for importer, modname, ispkg in pkgutil.walk_packages(
        mod.__path__, prefix=pkg_name + "."
    ):
        try:
            submod = importlib.import_module(modname)
            process_module(submod, modname)
        except Exception:
            continue

emit(records)
