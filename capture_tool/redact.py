"""Strip the user's name from text, and reduce settings.json to an allowlist."""
import getpass
import os
import re
import sys

_PLACEHOLDER = "<user>"
_MARK = "\x00"  # stands in for the placeholder so a name can't match inside it

# \, \\ (JSON-escaped) or / around Users / home.
_PREFIX = r"((?:\\+|/+)(?:users|home)(?:\\+|/+))"
# A folder name followed by a separator may hold spaces and punctuation.
_FOLDER_MID = r'[^\\/:*?"<>|\r\n\x00]+(?=[\\/])'
# At the end of a path, take the rest of the line / quoted string: over-redacting
# beats leaving a surname behind.
_FOLDER_END = r'[^\\/:*?"\'<>|,;()\[\]\r\n\t\x00]+'
_ANY_FOLDER = re.compile(_PREFIX + f"(?:{_FOLDER_MID}|{_FOLDER_END})", re.IGNORECASE)


def _default_names():
    names = [os.environ.get("USERNAME")]
    try:
        names.append(getpass.getuser())
    except Exception:
        pass
    names.append(os.path.basename(os.path.expanduser("~")))
    return names


def _clean_names(names):
    if names is None:
        names = _default_names()
    elif isinstance(names, str):
        names = [names]
    unique = {n.lower(): n for n in names if n and n != "~"}
    return sorted(unique.values(), key=len, reverse=True)


def redact(text, names=None):
    names = _clean_names(names)
    repl = lambda m: m.group(1) + _MARK
    if names:
        known = "|".join(re.escape(n) for n in names)
        text = re.sub(_PREFIX + f"(?:{known})" + r"""(?=[\\/"',;)\]\r\n]|$)""",
                      repl, text, flags=re.IGNORECASE)
    text = _ANY_FOLDER.sub(repl, text)
    # Very short names would shred ordinary words, so only paths cover them.
    long_names = [re.escape(n) for n in names if len(n) >= 3]
    if long_names:
        # The prefix matches first, so a user called "user" leaves "Users" alone.
        text = re.sub(f"{_PREFIX}|" + "|".join(long_names),
                      lambda m: m.group(1) or _MARK, text, flags=re.IGNORECASE)
    return text.replace(_MARK, _PLACEHOLDER)


def redact_obj(obj, names=None, *, free_form=None, verbatim=()):
    """redact() over every string in a dict/list tree. Keys are redacted too,
    or, with `free_form`, only inside the values under those keys (the rest are
    fixed schema fields). String values under a `verbatim` key (hex, ids) are
    left as they are."""
    names = _clean_names(names)

    def walk(o, free):
        if isinstance(o, str):
            return redact(o, names)
        if isinstance(o, dict):
            return {(redact(k, names) if free and isinstance(k, str) else k):
                    (v if k in verbatim and isinstance(v, str)
                     else walk(v, free or k in (free_form or ())))
                    for k, v in o.items()}
        if isinstance(o, (list, tuple)):
            return [walk(v, free) for v in o]
        return o

    return walk(obj, free_form is None)


def settings_summary(settings_dict):
    """Only these fields ever leave the machine; nothing is copied wholesale."""
    s = settings_dict if isinstance(settings_dict, dict) else {}
    games = s.get("games") if isinstance(s.get("games"), dict) else {}
    glob = s.get("globals") if isinstance(s.get("globals"), dict) else {}
    profiles = s.get("profiles")

    def opt_bool(v):
        return v if isinstance(v, bool) else None

    stats = opt_bool(s.get("collectKeyStats"))
    section = glob.get("section")
    if not (isinstance(section, str) and re.fullmatch(r"[a-z0-9_-]{1,32}", section)):
        section = None
    return {
        "startMinimized": s.get("startMinimized") is True,
        "autoUpdate": opt_bool(s.get("autoUpdate")),
        # Unset means on under Windows (app_web._stats_default_enabled).
        "collectKeyStats": sys.platform.startswith("win") if stats is None else stats,
        "games.autoSwitch": opt_bool(games.get("autoSwitch")),
        "globals.autoConnect": glob.get("autoConnect") is True,
        "globals.section": section,
        "profile_count": len(profiles) if isinstance(profiles, list) else 0,
    }
