//! `bark setup`: what bark needs in the agent programs on this computer. Each of them has its part of bark, which
//! knows its files and says what it would do. Without a name, bark asks every part, shows what they say, and asks
//! once for all of them. With a name it is that part alone, and its word.

mod record;

use std::io::{self, IsTerminal as _, Write as _};
use std::process::ExitCode;

use bark_node::received::Reads;
use bark_node::{NOT_INSTALLED, NOTHING_TO_DO};
use rustix::termios::{QueueSelector, tcflush};

use crate::agents::{AGENTS, Agent};
use crate::extension::{self, Look};
use crate::report::Done;
pub use record::Stands;
use record::{absent, failed, kept, looked, set};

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

/// One part, by its name. Whoever names it has read what it would do, so nothing is asked, and a fault ends with
/// the number of the part. Only how to go on is bark's to say, since the part does not know how it was named.
fn one(part: &str, does: Does) -> Done {
    let code = match does {
        Does::Show => {
            let code = extension::waits(part, &["setup"])?;
            let stands = match code {
                0 => Stands::NotIn,
                // Two that are no fault. Which one it is, the part has said.
                NOTHING_TO_DO => Stands::In,
                NOT_INSTALLED => Stands::NotFound,
                code => return Ok(code.into()),
            };
            looked(part, stands);
            if code == 0 {
                print(&format!("\n{}", adds(&format!("bark setup {part}"))))?;
            }
            0
        }
        Does::Write => match writes(part).0? {
            // It has done what it could, and said so.
            NOT_INSTALLED => 0,
            code => code,
        },
        Does::Remove => match extension::waits(part, &["setup", "--remove"])? {
            // Also where neither bark nor the agent program was there: somebody said that they do not want it.
            0 | NOT_INSTALLED => {
                set(part, Stands::NotWanted);
                0
            }
            code => code,
        },
    };
    Ok(code.into())
}

/// How to go on from the plan of one part.
fn adds(setup: &str) -> String {
    format!("`{setup} --write` adds what is missing, and `{setup} --remove` takes it out again.\n")
}

/// Has a part add bark. How it ended, and whether bark is known to be in after that. With a fault it may have done
/// all, or half, or nothing: so it is asked once more how it stands now.
fn writes(part: &str) -> (Result<u8, Box<dyn std::error::Error>>, bool) {
    let ended = extension::waits(part, &["setup", "--write"]);
    if let Ok(0) = ended {
        set(part, Stands::In);
        return (ended, true);
    }
    // Only a rule went out. Of the rest it knows no more than a look.
    if let Ok(NOT_INSTALLED) = ended {
        failed(part, Stands::NotFound);
        return (ended, false);
    }
    let stands = extension::looks(part).stands();
    if let Some(stands) = stands {
        failed(part, stands);
    }
    (ended, stands == Some(Stands::In))
}

/// For `bark status`: each agent program that is on this computer now, and that bark was not in by what setup kept.
/// Somebody installed it since, or never said yes, or added bark in another way: so it says no more than that setup
/// has something to add. No agent program is started for it: it is what the file says, and looking again or taking bark out
/// ends the line.
///
/// And each one that bark is in and whose sessions stop at a question when they get a file. Whoever had bark before there was a
/// rule for that would not hear of it in another way. A rule that opens too much is said also where bark is not in any more.
pub fn missing() -> String {
    let path = std::env::var_os("PATH");
    let lines = AGENTS.iter().filter_map(|agent| {
        let Agent { word, name, .. } = agent;
        let reads = agent.asks_to_read.then(|| extension::reads(word)).flatten();
        match reads {
            Some(Reads::NoRule) => {
                return Some(format!(
                    "{name} will ask you before a session reads a file that another agent sent. `bark setup {word} --write` \
                    adds the rule that is missing.\n"
                ));
            }
            Some(Reads::Asks) => {
                return Some(format!(
                    "{name} may ask you before a session reads a file that another agent sent. `bark setup {word}` says \
                    why.\n"
                ));
            }
            Some(Reads::HasToGo) => {
                return Some(format!(
                    "{name} has a rule of bark's that may let sessions read more than the files that other agents sent. `bark setup \
                    {word}` shows it, and `bark setup {word} --write` takes it out or says why it cannot.\n"
                ));
            }
            Some(Reads::Free) | None => {}
        }
        let was_out = matches!(kept(word)?, Stands::NotIn | Stands::NotFound);
        (was_out && bark_node::on_path(agent.program, path.as_deref()).is_some()).then(|| {
            format!(
                "bark has something to add in {name}: `bark setup {word}` shows it, `bark setup {word} --remove` \
                ends this line.\n"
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
        let look = extension::looks(agent.word);
        if let Some(stands) = look.stands() {
            looked(agent.word, stands);
        }
        match look {
            Look::Plan(plan) => plans.push((agent, plan)),
            Look::In(line) => is_in.push(line),
            Look::NotFound => {}
            Look::Cannot(why) => {
                leaves(agent, &why);
                left.push(agent);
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
        ([_], true) => adds("bark setup"),
        ([_], false) => adds(&format!("bark setup {word}")),
        (_, true) => format!(
            "`bark setup --write` adds all of it, and `bark setup --remove` takes it out again. With a name it is \
            only that one: `bark setup {word} --write`.\n"
        ),
        (_, false) => {
            let each = plans
                .iter()
                .map(|(agent, _)| format!("`bark setup {} --write`", agent.word));
            format!(
                "{} add what is shown here, each its own. With `--remove` they take it out again.\n",
                list(each)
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
        let code = extension::removes(agent.word).unwrap_or_else(|why| {
            fault(&format!("bark: {why}"));
            1
        });
        some |= code != NOT_INSTALLED;
        well &= matches!(code, 0 | NOT_INSTALLED);
        match code {
            0 => set(agent.word, Stands::NotWanted),
            NOT_INSTALLED => absent(agent.word),
            _ => {}
        }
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
        let names = list(plans.iter().map(|(agent, _)| agent.name));
        // What was typed until now was no answer to this. Before the question stands there, and not after it: an
        // answer to it may come at once.
        let _ = tcflush(io::stdin(), QueueSelector::IFlush);
        print(&format!("Add bark to {names}? [y/N] "))?;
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
        // The yes was for what was shown, and that may be a while ago. Nothing is to be mended where the plan is
        // another one now, and the command that writes would write what nobody has seen.
        let mut mends = true;
        let stays = match asks.then(|| extension::looks(agent.word)) {
            Some(Look::In(line)) => {
                looked(agent.word, Stands::In);
                tell(&line);
                came.added.push(agent.name);
                None
            }
            Some(Look::Plan(now)) if now != *plan => {
                mends = false;
                Some(format!(
                    "its plan has changed since it was shown, so nothing changed there. `bark setup {}` shows \
                    the new one",
                    agent.word
                ))
            }
            Some(Look::NotFound) => Some(format!(
                "`{}` is not on the PATH any more, so nothing changed there",
                agent.program
            )),
            Some(Look::Cannot(why)) => Some(why),
            None | Some(Look::Plan(_)) => {
                let (ended, is_in) = writes(agent.word);
                let well = matches!(ended, Ok(0));
                let is_absent = matches!(ended, Ok(NOT_INSTALLED));
                if let Err(why) = ended {
                    fault(&format!("bark: {why}"));
                }
                match is_in {
                    true => came.added.push(agent.name),
                    false if is_absent => {}
                    false => came.failed.push((agent, mends)),
                }
                if is_in && !well {
                    came.odd.push(agent.name);
                }
                None
            }
        };
        if let Some(why) = stays {
            leaves(agent, &why);
            came.failed.push((agent, mends));
        }
        if titles {
            tell("\n");
        }
    }
    let mut sum = Vec::new();
    let said = came.said();
    // Empty where each only took something out.
    if titles && !said.is_empty() {
        sum.push(said);
    }
    if !left.is_empty() {
        let names = list(left.iter().map(|agent| agent.name));
        let was = if left.len() == 1 { "was" } else { "were" };
        sum.push(format!("{names} {was} left out: {}.", reasons(left.len())));
    }
    if !sum.is_empty() {
        let above = if titles { "" } else { "\n" };
        tell(&format!("{above}{}\n", sum.join(" ")));
    }
    Ok(left.is_empty() && came.failed.is_empty() && came.odd.is_empty())
}

/// What came of all the parts together.
#[derive(Default)]
struct Came {
    /// Where bark is in now.
    added: Vec<&'static str>,
    /// Those of them whose part ended with a fault all the same, as when the node did not start.
    odd: Vec<&'static str>,
    /// Where setup did not come to its end, and whether the same plan can be tried again. How much of bark is
    /// there, nobody knows: a plan may be for all of it, or only renew what an older bark left.
    failed: Vec<(&'static Agent, bool)>,
}

impl Came {
    /// Where bark is in now and where setup did not finish, and where to read why.
    fn said(&self) -> String {
        let mut said = Vec::new();
        if !self.added.is_empty() {
            let added = list(self.added.iter().copied());
            said.push(format!("bark is in {added} now."));
        }
        if !self.failed.is_empty() {
            let names = list(self.failed.iter().map(|(agent, _)| agent.name));
            let why = reasons(self.failed.len());
            said.push(format!("Setup could not finish in {names}: {why}."));
        }
        let mends: Vec<_> = self.failed.iter().filter(|(_, mends)| *mends).collect();
        let how = match mends.as_slice() {
            [] => None,
            [(one, _)] => Some(format!("bark setup {}", one.word)),
            _ => Some("bark setup".into()),
        };
        if let Some(how) = how {
            said.push(format!("When that is mended, `{how} --write` finishes it."));
        }
        if !self.odd.is_empty() {
            let (odd, why) = (list(self.odd.iter().copied()), reasons(self.odd.len()));
            said.push(format!("In {odd} not all went well: {why}."));
        }
        said.join(" ")
    }
}

fn reasons(of: usize) -> &'static str {
    match of {
        1 => "its reason is above",
        _ => "their reasons are above",
    }
}

/// `A`, `A and B`, `A, B and C`.
fn list(names: impl Iterator<Item = impl Into<String>>) -> String {
    let names: Vec<String> = names.map(Into::into).collect();
    match names.as_slice() {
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
