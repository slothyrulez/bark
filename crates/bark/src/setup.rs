//! `bark setup`: what bark needs in the agent programs on this computer. Each of them has its part of bark, which
//! knows its files and says what it would do. Without a name, bark asks every part, shows what they say, and asks
//! once for all of them. With a name it is that part alone, and its word.

mod record;

use std::io::{self, IsTerminal as _, Write as _};
use std::process::ExitCode;

use bark_node::{NOT_INSTALLED, NOTHING_TO_DO};

use rustix::termios::{QueueSelector, tcflush};

use crate::agents::{AGENTS, Agent};
use crate::extension::{self, Look};
use crate::report::Done;
use record::{Record, Stands, looked, set};

/// What somebody asked of `bark setup`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Show,
    Write,
    Remove,
}

pub fn setup(agent: Option<&str>, does: Does) -> Done {
    let part = agent.map(extension::named).transpose()?;
    match part {
        Some(part) => one(part, does),
        None => all(does),
    }
}

/// One part, by its name. Whoever names it has read what it would do, so nothing is asked, and how it ends is
/// its own word. Only how to go on is bark's to say, since the part does not know how it was named.
fn one(part: &str, does: Does) -> Done {
    let code = match does {
        Does::Show => {
            let code = extension::waits(part, &["setup"])?;
            return Ok(match code {
                0 => {
                    looked(part, Stands::NotIn);
                    print(&format!(
                        "\n`bark setup {part} --write` adds what is missing, and `bark setup {part} --remove` \
                        takes it out again.\n"
                    ))?;
                    ExitCode::SUCCESS
                }
                // Two that are no fault. Which one it is, the part has said.
                NOTHING_TO_DO => {
                    looked(part, Stands::In);
                    ExitCode::SUCCESS
                }
                NOT_INSTALLED => {
                    looked(part, Stands::NotFound);
                    ExitCode::SUCCESS
                }
                code => code.into(),
            });
        }
        Does::Write => {
            let code = extension::waits(part, &["setup", "--write"])?;
            if code == 0 {
                set(part, Stands::In);
            } else {
                after(part);
            }
            code
        }
        Does::Remove => {
            match extension::waits(part, &["setup", "--remove"])? {
                // Also where neither bark nor the agent program was there: somebody said that they do not want it.
                0 | NOT_INSTALLED => {
                    set(part, Stands::NotWanted);
                    0
                }
                code => code,
            }
        }
    };
    Ok(code.into())
}

/// A part that was asked to add bark ended with a fault. It may have done all, or half, or nothing: it is asked
/// once more how it stands now. Whether bark is in after that, where it is known.
fn after(part: &str) -> Option<bool> {
    let stands = match extension::looks(part) {
        Look::In(_) => Stands::In,
        Look::Plan(_) => Stands::NotIn,
        Look::NotFound => Stands::NotFound,
        Look::Cannot(_) => return None,
    };
    set(part, stands);
    Some(stands == Stands::In)
}

/// For `bark status`: each agent program that is on this computer now, and that setup never saw bark in. Somebody
/// installed it since, or never said yes, or added bark in another way: so it says no more than that setup had
/// something to add. Nothing is started for it: it is what the file says,
/// and looking again or taking bark out ends the line.
pub fn missing() -> String {
    let kept = Record::read();
    let path = std::env::var_os("PATH");
    let lines = AGENTS.iter().filter_map(|agent| {
        let was_out = matches!(kept.of(agent.word)?, Stands::NotIn | Stands::NotFound);
        let word = agent.word;
        (was_out && bark_node::on_path(agent.program, path.as_deref()).is_some()).then(|| {
            format!(
                "bark has something to add in {}: `bark setup {word}` shows it, `bark setup {word} --remove` \
                ends this line.\n",
                agent.name
            )
        })
    });
    let lines: Vec<_> = lines.collect();
    match lines.is_empty() {
        true => String::new(),
        false => format!("\n{}", lines.concat()),
    }
}

/// Every agent program that bark knows and has a part for, in the order of the table.
fn all(does: Does) -> Done {
    let mut left = Vec::new();
    let mut parts = Vec::new();
    for agent in &AGENTS {
        match extension::part(agent.word) {
            // A part for another agent program is not there in every bark.
            None => {}
            Some(Ok(())) => parts.push(agent),
            // It is no part of this bark, or the one that comes with every bark is missing. It is asked nothing.
            Some(Err(why)) => {
                leaves(agent, &why);
                left.push(agent);
            }
        }
    }
    if does == Does::Remove {
        return remove(&parts, left.is_empty());
    }
    let mut is_in = Vec::new();
    let mut plans = Vec::new();
    for agent in parts {
        match extension::looks(agent.word) {
            Look::NotFound => looked(agent.word, Stands::NotFound),
            Look::Cannot(why) => {
                leaves(agent, &why);
                left.push(agent);
            }
            Look::In(line) => {
                looked(agent.word, Stands::In);
                is_in.push(line);
            }
            Look::Plan(plan) => {
                looked(agent.word, Stands::NotIn);
                plans.push((agent, plan));
            }
        }
    }
    if left.is_empty() && is_in.is_empty() && plans.is_empty() {
        return Err(none());
    }
    if does == Does::Write {
        return write(&plans, &is_in, &left).map(ended);
    }
    let mut shown = is_in.concat();
    if !plans.is_empty() {
        shown += &shows(&plans, !is_in.is_empty());
        shown += &how(&plans, left.is_empty());
    }
    print(&shown)?;
    Ok(ended(left.is_empty()))
}

/// How to go on from the plans. The command without a name does all that there is, so it is named only where all was
/// shown: what was left out now may be there by the time that somebody types it.
fn how(plans: &[(&'static Agent, String)], whole: bool) -> String {
    let word = plans[0].0.word;
    match (plans, whole) {
        ([_], true) => "`bark setup --write` adds what is missing, and `bark setup --remove` takes it out again.\n".into(),
        (_, true) => format!(
            "`bark setup --write` adds all of it, and `bark setup --remove` takes it out again. With a name it is \
            only that one: `bark setup {word} --write`.\n"
        ),
        ([_], false) => format!(
            "`bark setup {word} --write` adds what is missing, and `bark setup {word} --remove` takes it out \
            again.\n"
        ),
        (_, false) => {
            let each = plans.iter().map(|(agent, _)| format!("`bark setup {} --write`", agent.word));
            let each: Vec<_> = each.collect();
            let each: Vec<_> = each.iter().map(String::as_str).collect();
            format!(
                "{} add what is shown here, each its own. With `--remove` they take it out again.\n",
                list(&each)
            )
        }
    }
}

/// Goes to every part, also where the agent program is not on this `PATH`: what bark has there is still there, and
/// whoever deletes bark next must hear of it. A part that has nothing there says so with a number of its own.
fn remove(parts: &[&Agent], mut well: bool) -> Done {
    // Whether there was anything to say, of any of them.
    let mut some = !well;
    for agent in parts {
        match extension::removes(agent.word) {
            Ok(NOT_INSTALLED) => {
                // Bark is not in it, whatever was kept. Not that somebody does not want it there: nobody named it.
                if Record::read().of(agent.word) != Some(Stands::NotWanted) {
                    set(agent.word, Stands::NotFound);
                }
                continue;
            }
            Ok(0) => set(agent.word, Stands::NotWanted),
            Ok(_) => well = false,
            Err(why) => {
                fault(&format!("bark: {why}"));
                well = false;
            }
        }
        some = true;
    }
    match some {
        true => Ok(ended(well)),
        false => Err(none()),
    }
}

/// Only where there is nothing at all that setup could do is one that was not found worth a word.
fn none() -> Box<dyn std::error::Error> {
    let names: Vec<_> = AGENTS.iter().map(|agent| agent.name).collect();
    let names = names.join(", ");
    format!("bark finds no agent program that it knows: {names}").into()
}

fn ended(well: bool) -> ExitCode {
    match well {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    }
}

fn leaves(agent: &Agent, why: &str) {
    fault(&format!("bark leaves {} out: {why}", agent.name));
}

/// The plans, each under the name of its agent program if there is more than one. After a line of its own if
/// something stands above them, and with one after each.
fn shows(plans: &[(&'static Agent, String)], below: bool) -> String {
    let mut shown = String::new();
    if below {
        shown.push('\n');
    }
    for (agent, plan) in plans {
        if plans.len() > 1 {
            shown += &format!("== {}\n\n", agent.name);
        }
        shown += plan;
        shown.push('\n');
    }
    shown
}

/// Adds what the plans say, after one yes for all of them. Whether all is in that somebody asked for.
fn write(
    plans: &[(&'static Agent, String)],
    is_in: &[String],
    left: &[&Agent],
) -> Result<bool, Box<dyn std::error::Error>> {
    print(&is_in.concat())?;
    if plans.is_empty() {
        return Ok(left.is_empty());
    }
    // Only where somebody reads the plans and can answer. A question that goes where the plans did not go would
    // ask about what nobody saw. Anything else is a script, or an agent: there the command is the yes.
    let asks =
        io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal();
    if asks {
        print(&shows(plans, !is_in.is_empty()))?;
        let names: Vec<_> = plans.iter().map(|(agent, _)| agent.name).collect();
        // What was typed until now was no answer to this. Before the question stands there, and not after it: an
        // answer to it may come at once.
        let _ = tcflush(io::stdin(), QueueSelector::IFlush);
        print(&format!("Add bark to {}? [y/N] ", list(&names)))?;
        let mut answer = String::new();
        // No answer, such as at the end of the input, is no yes.
        let _ = io::stdin().read_line(&mut answer);
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            print("\nNothing changed.\n")?;
            return Ok(false);
        }
    }
    // From here on nothing that cannot be shown ends it: whoever read it may have gone away, and what was begun is
    // done to its end.
    let tell = |text: &str| {
        let _ = print(text);
    };
    if asks || !is_in.is_empty() {
        tell("\n");
    }
    let titles = plans.len() > 1;
    let mut came = Came::default();
    for (agent, plan) in plans {
        if titles {
            tell(&format!("== {}\n\n", agent.name));
        }
        // The yes was for what was shown, and that may be a while ago.
        let now = match asks {
            true => again(agent, plan),
            false => Again::Same,
        };
        match now {
            Again::Same => match extension::waits(agent.word, &["setup", "--write"]) {
                Ok(0) => {
                    set(agent.word, Stands::In);
                    came.added.push(agent.name);
                }
                ended => {
                    if let Err(why) = ended {
                        fault(&format!("bark: {why}"));
                    }
                    // Where the part cannot say it now, nobody may be told that bark is in.
                    if after(agent.word).unwrap_or(false) {
                        came.added.push(agent.name);
                        came.odd.push(agent.name);
                    } else {
                        came.failed.push(*agent);
                    }
                }
            },
            Again::In(line) => {
                looked(agent.word, Stands::In);
                tell(&line);
                came.added.push(agent.name);
            }
            Again::Other(why) => {
                leaves(agent, &why);
                came.failed.push(*agent);
            }
        }
        if titles {
            tell("\n");
        }
    }
    let mut sum = Vec::new();
    if titles {
        sum.push(came.said());
    }
    if !left.is_empty() {
        let names: Vec<_> = left.iter().map(|agent| agent.name).collect();
        let (was, reasons) = match left {
            [_] => ("was", "its reason is"),
            _ => ("were", "their reasons are"),
        };
        sum.push(format!("{} {was} left out: {reasons} above.", list(&names)));
    }
    if !sum.is_empty() {
        let above = if titles { "" } else { "\n" };
        tell(&format!("{above}{}\n", sum.join(" ")));
    }
    Ok(left.is_empty() && came.failed.is_empty() && came.odd.is_empty())
}

/// How a part stands right before it would write.
enum Again {
    /// It would still do what was shown.
    Same,
    /// Somebody else has done it by now. Its line about that.
    In(String),
    /// It would do something else, or cannot say.
    Other(String),
}

fn again(agent: &Agent, plan: &str) -> Again {
    match extension::looks(agent.word) {
        Look::Plan(now) if now == plan => Again::Same,
        Look::Plan(_) => {
            Again::Other("its plan has changed since it was shown, so nothing changed there".into())
        }
        Look::In(line) => Again::In(line),
        Look::NotFound => Again::Other(format!(
            "`{}` is not on the PATH any more, so nothing changed there",
            agent.program
        )),
        Look::Cannot(why) => Again::Other(why),
    }
}

/// What came of all the parts together.
#[derive(Default)]
struct Came {
    /// Where bark is in now.
    added: Vec<&'static str>,
    /// Those of them whose part ended with a fault all the same, as when the node did not start.
    odd: Vec<&'static str>,
    failed: Vec<&'static Agent>,
}

impl Came {
    fn said(&self) -> String {
        let said = stands(&self.added, &self.failed);
        let reasons = match self.odd.as_slice() {
            [] => return said,
            [_] => "its reason is",
            _ => "their reasons are",
        };
        format!(
            "{said} In {} not all went well: {reasons} above.",
            list(&self.odd)
        )
    }
}

/// Where bark is in now and where not.
fn stands(added: &[&str], failed: &[&Agent]) -> String {
    let names: Vec<_> = failed.iter().map(|agent| agent.name).collect();
    let mended = match failed {
        [] => String::new(),
        [one] => format!(
            ": its reason is above. When that is mended, `bark setup {} --write` adds it.",
            one.word
        ),
        _ => {
            ": their reasons are above. When that is mended, `bark setup --write` adds them.".into()
        }
    };
    match (added, failed) {
        (_, []) => format!("bark is in {} now.", list(added)),
        ([], _) => format!("bark is not in {}{mended}", list(&names)),
        _ => {
            let (added, names) = (list(added), list(&names));
            format!("bark is in {added} now, but not in {names}{mended}")
        }
    }
}

/// `A`, `A and B`, `A, B and C`.
fn list(names: &[&str]) -> String {
    match names {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// At once, so that it stands before what a part says next.
fn print(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(text.as_bytes())?;
    stdout.flush()
}

/// For faults of bark itself. Unlike `eprintln!`, it goes on where nobody can read it any more: `bark setup --write`
/// is not to stop half way for that.
fn fault(text: &str) {
    let _ = writeln!(io::stderr(), "{text}");
}
