"""The ask a finished reply leaves open, read whole from its prose. The replies keep the shape of real ones
that reached the person as "Needs You" with the ask cut off, or with no ask in them at all."""
import pytest

from gateway.ask_reading import UNWORDED, closing_ask

LONG = 'The packages were rebuilt and every check on the list passed on both systems. ' * 30
BLOCKS = '\n\n::blocks{id="14300cee"}\n\n'


@pytest.mark.parametrize('reply, ask', [
    (LONG + BLOCKS + '**Can Paula take v0.0.1 down now?** I recommend yes. It can be undone.', 'Can Paula take v0.0.1 down now?'),
    (LONG + '\n\n**Question for Sam:** may I rent a machine for two hours, at about $0.53 an hour? Without it, '
     'that card stays untested.', 'Question for Sam: may I rent a machine for two hours, at about $0.53 an hour?'),
    ('**Want me to apply to the program for you?** It pays 15%.\n\n' + LONG, 'Want me to apply to the program for you?'),
    ('Both are built.\n\nWhich colour should it be?' + BLOCKS, 'Which colour should it be?'),
    ('**Sam, can you restart the Mac and log back in?** It needs a password.\n\n' + LONG,
     'Sam, can you restart the Mac and log back in?'),
])
def test_a_question_is_read_whole_wherever_it_sits(reply, ask):
    kind, text, _, worded = closing_ask(reply)
    assert (kind, text, worded) == ('question', ask, True)


@pytest.mark.parametrize('reply', [
    'Flora, the picture-size limit is done. **Paula can merge `f484780`** from `windows`.' + BLOCKS + '**Next: Paula**, to merge it.',
    "Flora, **I haven't published 0.0.13, because Anthony hasn't written his GO yet**.\n\n> GO for `5d2decc`?\n\n"
    'If he has already decided, send me his exact words and I will start publishing.',
    "It waits for Maggie's server move. **You don't need to do anything for this.** She will message me.",
    'Nothing of mine is running, so **please message me when Ernest posts his result**.',
    'Why did it fail? The cache was stale.\n\nIt is fixed and merged.',
    'A background check will tell me what changed once the build ends.',
    'Opened the pull request; it needs your review.',
    '## What changed?\n\nThe limit is gone.\n\n```\nReady?\n```', '', None,
])
def test_a_report_or_a_word_to_another_agent_asks_nothing(reply):
    assert closing_ask(reply) is None


def test_a_question_put_to_another_agent_is_not_worded_for_the_person():
    text = 'Griffin: can I have the workstation from 4:00 to 4:45?'
    assert closing_ask(LONG + '\n\n' + text) == ('question', text, '', False)
    text = "Flora, can you get Griffin's yes for 6:20 to 6:40?"
    assert closing_ask(LONG + '\n\n' + text) == ('question', text, '', False)
    text = 'Christopher, can you unlock the Mac?'
    assert closing_ask(LONG + '\n\n' + text) == ('question', text, '', True)


@pytest.mark.parametrize('reply', [
    LONG + '\n\n**One thing I still need from you:** sign in to the mail account in Chrome.',
    "The emails are sent, so I'm leaving the card in Needs You for the password.",
    'Run the installer on the laptop. Tell me when it is done and I will check it.',
    'Should I ' + 'really ' * 120 + 'do it?',
    '**The fix is on the phone.** **Please do this:** start a new chat and send "hi".\n\n' + LONG,
    '**Your one step:** in the new build, swipe past the last chat.\n\n' + LONG,
    'The layout is built, but it needs your sudo to install.\n\n' + LONG,
    'All four tools are ready. **I need your pick on the file:**\n\n1. Use the old copy.\n2. Skip it.\n\n' + LONG,
])
def test_a_need_it_cannot_quote_whole_is_left_for_an_agent_to_word(reply):
    assert closing_ask(reply) == ('task', UNWORDED, '', False)


@pytest.mark.parametrize('question', ['How do you want to run it?', 'Where would you like to start?'])
def test_an_open_choice_is_read_when_its_options_follow_it(question):
    reply = f'{LONG}\n\n{question}\n\n1. **Slowly:** one at a time.\n2. **Quickly:** all at once.\n\nBoth are safe.'
    assert closing_ask(reply)[:2] == ('question', question)


@pytest.mark.parametrize('line, asks', [
    ('**Approval needed from Christopher:** publish the sample build.', True),
    ('**Steps for Christopher on Monday, at the laptop**: open the sample app.', True),
    ('**Approval needed from Flora:** publish the sample build.', False),
    ('**Steps for the installer:** unpack, then copy.', False),
    ('Try this now, no restart needed: press the button.', True),
    ('There is no reason to try this now.', False),
])
def test_a_task_for_the_person_is_seen_when_a_report_names_him_or_a_no_follows(line, asks):
    assert closing_ask(line + '\n\n' + LONG) == (('task', UNWORDED, '', False) if asks else None)


def test_a_late_ask_survives_a_long_report_and_a_block_tag():
    report = '::blocks{id="0a1b2c3d"}\n\n' + ' '.join(f'Check {n} passed on the sample.' for n in range(70))
    ask = 'May I rent a test machine for an hour, at about $1?'
    kind, text, why, worded = closing_ask(f'{report}\n\n**{ask}** Without it the sample stays untested.')
    assert (kind, text, why, worded) == ('question', ask, 'Without it the sample stays untested.', True)


def test_a_report_that_says_nothing_is_needed_asks_nothing():
    assert closing_ask(LONG + '\n\nThere is nothing for you to do. The other agent has the next step.') is None
