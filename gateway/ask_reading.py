"""What a finished reply still asks for, read from its prose when the thread did not call ``desktop_project ask``.

Nothing here cuts a sentence. A question is returned whole. A reply that only says it needs the person, or
asks in more words than an ask may hold, is returned unworded: an agent has to state it before he sees it.
"""
import re

from gateway.asks import TEXT_MAX
from hermes_cli import agent_names

UNWORDED = ('This thread says it still needs something from the user. Read its last reply and say exactly what: '
            'one question, or one task no agent can do.')

_NOT_PROSE = re.compile(r'```.*?(?:```|\Z)|::[a-z][\w-]*(?:\{[^}\n]*\}?)?|MEDIA:\S+', re.DOTALL)
_SKIPPED = re.compile(r'\s*(?:>|\||#{1,6}\s)')
_MARKS = re.compile(r'\*\*|__|`|^\s*(?:[-*+]|\d+[.)])\s+', re.MULTILINE)
_LINK = re.compile(r'\[([^\]]+)\]\([^)]+\)')
_SENTENCE = re.compile(r'(?<=[.!?])["”’)]*\s+')
# A question that asks leave or a decision, or is addressed to him, counts wherever it sits. Any other
# question counts only in the closing paragraph: earlier in a reply it is usually rhetorical.
_REQUEST = re.compile(
    r'(?:^|[:,]\s+)(?:(?:(?:how|where|what|when) )?(?:do|would) you (?:want|like|prefer|mind)|want me to|(?:should|shall|may|can|could) (?:i|we)|'
    r'ok(?:ay)? (?:to|if)|is it ok(?:ay)?|which (?:one |option )?(?:do|would|should) )|^(?:one |my )?question for\b|^(?:\w+, )?(?:can|could|would|will) you\b',
    re.IGNORECASE)
# Work that is ready to look at is a result, not an ask: "needs your review" is left out on purpose.
_CLAIM = re.compile(
    r"\bneeds? (?:from|by) you\b|\bin needs you\b|\b(?:i|we)(?: still)? need you to\b|\bonly you can\b|"
    r"\bwaiting (?:on|for) you to\b|\b(?:tell me|let me know) (?:when|once)\b|\bonce you approve\b|"
    r"\bplease (?:approve|accept)\b|\b(?:say|reply|send me a) [\"“']\w|\bsay go\b|\bonce you(?:'ve| have)? (?:tell|told|done|unlocked|signed)\b|"
    r"(?<!will )\btell me (?:how it went|which|whether|if|what)\b|"
    r"\b(?:needs?|takes?|waiting (?:on|for)|ready for|awaiting) (?:only )?your\b(?! review)|\bi need your\b|\byour (?:one|next|only) step\b|"
    r"\bnext step is yours\b|\bplease (?:do this|save|unlock|restart|run|order|sign|open)\b|\bdo this now\b|\btry this\b|"
    r"\byou need to\b|\bready (?:for you )?to try\b|\b(?:ask|decision|approval) for \w+:", re.IGNORECASE)
_ADDRESSED = re.compile(r'^(\w+)[,:] (?:can|could|would|will|may) (?:you|i|we)\b', re.IGNORECASE)
# A report written for another agent names the person instead of saying "you".
_NAMED = re.compile(r'\b(?:(?:approval|decision|answer|input) needed from|steps? for) (\w+)\b[^.?!]*:', re.IGNORECASE)
_NEGATED = re.compile(r"\b(?:no|not|nothing|never|none|without|isn't|don't|doesn't|won't)\b", re.IGNORECASE)


def _paragraphs(reply):
    text = _NOT_PROSE.sub('\n\n', reply or '')
    lines = ['' if _SKIPPED.match(line) else line for line in text.splitlines()]
    for block in re.split(r'\n\s*\n|\n(?=\s*(?:[-*+]|\d+[.)])\s)', '\n'.join(lines)):
        if flat := ' '.join(_LINK.sub(r'\1', _MARKS.sub('', block)).split()):
            yield _SENTENCE.split(flat)


def _to_an_agent(text):
    """"Flora, can you ...?" is one agent asking another: it reaches the person only once an agent rewords it."""
    addressed = _ADDRESSED.match(text)
    return bool(addressed) and addressed[1] in agent_names.names()


def _claims(sentence):
    """Whether *sentence* says the person has something to do. Only a "no" before the claim denies it."""
    named = _NAMED.search(sentence)
    if named and named[1][0].isupper() and named[1] not in agent_names.names():
        return True
    return any(not _NEGATED.search(sentence[:claim.start()]) for claim in _CLAIM.finditer(sentence))


def closing_ask(reply):
    """``(kind, text, why, worded)`` for what *reply* leaves open, or None when it asks for nothing."""
    paragraphs = list(_paragraphs(reply))
    for back, sentences in enumerate(reversed(paragraphs)):
        asked = [index for index, sentence in enumerate(sentences)
                 if sentence.endswith('?') and (back == 0 or _REQUEST.search(sentence))]
        if asked:
            text = ' '.join(sentences[asked[0]:asked[-1] + 1])
            if len(text) > TEXT_MAX:
                return 'task', UNWORDED, '', False
            why = ''
            for sentence in sentences[asked[-1] + 1:]:
                if len(why) + len(sentence) >= TEXT_MAX:
                    break
                why = f'{why} {sentence}'.strip()
            return 'question', text, why, not _to_an_agent(text)
    if any(_claims(sentence) for sentences in paragraphs for sentence in sentences):
        return 'task', UNWORDED, '', False
    return None
