"""The rule for a title an agent types: two to four words that say the end goal."""
import re

TITLE_WORDS = 4
TITLE_CHARS = 28
#: What an agent reads beside a title field.
TITLE_RULE = ('Two to four words, about 28 characters: what the user gets when it is done, such as "Send never blocked". '
              'No all-caps codes, step or PR numbers, project name, or words like fix, build or implement.')
GOAL_RULE = ('The bigger goal this thread serves, in two to four words, such as "Fleet". Threads with the same goal are '
             'listed together, so give each the exact same text. Leave it empty for work that stands alone.')

_ASIDE = re.compile(r'\s*[(\[][^)\]]*[)\]]')
_CODE = re.compile(r'^[A-Z0-9][A-Z0-9 .&/_-]*:\s+(?=\S)')
_CLAUSE = re.compile(r'[,;:]\s|\s[-\u2013\u2014]\s|\.\s')
_VERBS = frozenset({'fix', 'build', 'implement', 'investigate', 'add', 'create'})
_ARTICLES = frozenset({'the', 'a', 'an', 'this', 'my'})
_DANGLING = _ARTICLES | {'and', 'or', 'of', 'to', 'in', 'on', 'for', 'with', 'from', 'by', 'at', 'when', 'that', 'is'}


def short_title(text):
    """``text`` cut to the rule. One that already follows it comes back as it is; a script without
    spaces between words is left to the title field's own limit."""
    text = ' '.join(text.split())
    fits = len(text.split()) <= TITLE_WORDS and len(text) <= TITLE_CHARS
    if not text.isascii() and len(text.split()) <= TITLE_WORDS or fits and not _CODE.match(text):
        return text
    plain = _CODE.sub('', _ASIDE.sub('', text)).strip() or text
    words = _CLAUSE.split(plain, maxsplit=1)[0].split()
    if len(words) > 2 and words[0].lower() in _VERBS:
        words = words[1:]
    words = [word for word in words if word.lower() not in _ARTICLES] or words
    kept = []
    for word in words[:TITLE_WORDS]:
        if kept and len(' '.join([*kept, word])) > TITLE_CHARS:
            break
        kept.append(word)
    while len(kept) > 1 and kept[-1].lower() in _DANGLING:
        kept.pop()
    title = ' '.join(kept).rstrip('.,;:')[:80]
    return title[:1].upper() + title[1:] if title else text
