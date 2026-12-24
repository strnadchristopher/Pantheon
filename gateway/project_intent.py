"""Recognize a direct request to work on a named project, without a model call.

Only read the opening clause. A name in pasted code, a quote or the body of a
question isn't permission to file the chat. Never infer a filesystem path.
"""
import re
from pathlib import Path

_OPEN = re.compile(
    r"^\s*(?:(?:hey|okay|ok|alright|please|yo|so)[,!: ]+){0,3}"
    r"(?:(?:let['’]?s|can we|could we|can you|i want to|i wanna|we should)\s+)?"
    r"(?:(?:start|continue|get back to)\s+)?"
    r"(?:(?:work|working)\s+on|go back to|switch to|pick up|"
    r"(?:start|create|make|build)\s+(?:a\s+)?(?:new\s+)?(?:project|app)\s+(?:called|named))\s+"
    r"(?:the\s+)?(?:project\s+)?", re.IGNORECASE,
)
_NAME = re.compile(r"[\w][\w-]*(?:[ .][\w-]+){0,5}")
_GENERIC = frozenset('this that it stuff something anything my our your another some fixing making today tomorrow more things thing these those'.split())


def facts_of(project):
    """A project as the name matchers and the first-prompt helper read it, nicknames included."""
    return {**project.to_dict(), 'aliases': project.aliases}


def _aliases(project):
    yield project['name']
    yield project.get('slug')
    yield from project.get('aliases') or ()
    if project.get('primary_path'):
        yield Path(project['primary_path']).name


def _match(target, name):
    if not name or not target.casefold().startswith(name.casefold()):
        return False
    rest = target[len(name):]
    return not rest or (rest[0] in ' ,.!?:;\n' and not re.match(r'\s*(?:and|or|&)\s+', rest, re.IGNORECASE))


def _new_name(target, named):
    quoted = re.match(r'''["“`]([^"”`\n]{2,64})["”`]''', target)
    name = quoted[1] if quoted else re.split(r'[,!?:;\n]|\.(?:\s|$)', target, maxsplit=1)[0].strip()
    if not 2 <= len(name) <= 64 or not _NAME.fullmatch(name):
        return None
    parts = name.split()
    if parts[0].casefold() in _GENERIC or not any(c.isalpha() for c in name):
        return None
    # A bare new name needs a proper noun. Lowercase repo names are matched above.
    if not (quoted or named) and not all(part[0].isupper() for part in parts):
        return None
    return name


def explicit_name(text, facts):
    match = _OPEN.match(text[:512])
    if not match:
        return None
    target = text[match.end():match.end() + 256].strip()
    if not target:
        return None
    known = [(alias, project['name']) for project in facts['projects'] for alias in _aliases(project) if alias]
    known.extend((name, name) for name in facts['repos'])
    matches = [(len(alias), name) for alias, name in known if _match(target, alias)]
    if matches:
        longest = max(size for size, _ in matches)
        names = {name for size, name in matches if size == longest}
        # A linked folder is an alias, not a second project named after the repo.
        existing = {p['name'] for p in facts['projects'] if p['name'] in names}
        choices = existing or names
        return next(iter(choices)) if len(choices) == 1 else None
    return _new_name(target, bool(re.search(r'\b(?:called|named)\s+', match[0], re.IGNORECASE)))


def ensure_project(conn, name):
    """Never silently revive an archived project or fork it under a new slug."""
    from hermes_cli import projects_db as db
    # An active project answers first: it may carry the name of an archived one it replaced.
    for project in sorted(db.list_projects(conn, include_archived=True), key=lambda p: p.archived):
        if any(alias and alias.casefold() == name.casefold() for alias in _aliases(facts_of(project))):
            return (None if project.archived else project.to_dict()), False
    pid = db.create_project(conn, name=name, color=db.pick_color(conn), auto_created=True)
    return db.get_project(conn, pid).to_dict(), True


def match_existing(projects, value, *, allow_aliases=True):
    """Resolve a selected project by id, name, slug or the linked folder's name or a nickname."""
    exact = next((project for project in projects if project.id == value), None)
    if exact is not None:
        return exact
    matches = [project for project in projects
               if any(alias and alias.casefold() == value.casefold() for alias in (
                   _aliases(facts_of(project)) if allow_aliases else (project.name,)))]
    return matches[0] if len(matches) == 1 else None
