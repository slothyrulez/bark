//! `bark setup`: what bark needs in the agent programs on this computer. Each of them has its part of bark, which
//! knows its files and says what it would do. Without a name, bark asks every part, shows what they say, and asks
//! once for all of them. With a name it is that part alone, and its word.

mod record;

use std::io::{self, IsTerminal as _, Write as _};
use std::process::ExitCode;

use bark_node::{NOT_INSTALLED, NOTHING_TO_DO};

use crate::agents::{AGENTS, Agent};
use crate::extension::{self, Look};
use crate::report::Done;
pub use record::{Record, Stands};

/// What somebody asked of `bark setup`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Does {
    Show,
    Write,
    Remove,
}

pub fn setup(agent: Option<&str>, does: Does) -> Done {
    let part = agent.map(extension::named).transpose()?;
    let mut kept = Record::read();
    let ended = match part {
        Some(part) => one(part, does, &mut kept),
        None => all(does, &mut kept),
    };
    kept.keep();
    ended
}

/// One part, by its name. Whoever names it has read what it would do, so nothing is asked, and how it ends is
/// its own word. Only how to go on is bark's to say, since the part does not know how it was named.
fn one(part: &str, does: Does, kept: &mut Record) -> Done {
    let code = match does {
        Does::Show => {
            let code = extension::waits(part, &["setup"])?;
            return Ok(match code {
                0 => {
                    kept.looked(part, Stands::NotIn);
                    print(&format!(
                        "\n`bark setup {part} --write` adds what is missing, and `bark setup {part} --remove` \
                        takes it out again.\n"
                    ))?;
                    ExitCode::SUCCESS
                }
                // Two that are no fault. Which one it is, the part has said.
                NOTHING_TO_DO => {
                    kept.looked(part, Stands::In);
                    ExitCode::SUCCESS
                }
                NOT_INSTALLED => {
                    kept.looked(part, Stands::NotFound);
                    ExitCode::SUCCESS
                }
                code => code.into(),
            });
        }
        Does::Write => {
            let code = extension::waits(part, &["setup", "--write"])?;
            if code == 0 {
                kept.set(part, Stands::In);
            } else {
                after(part, kept);
            }
            code
        }
        Does::Remove => {
            let code = extension::waits(part, &["setup", "--remove"])?;
            if code == 0 {
                kept.set(part, Stands::NotWanted);
            }
            code
        }
    };
    Ok(code.into())
}

/// A part that was asked to add bark ended with a fault. It may have done all, or half, or nothing: it is asked
/// once more how it stands now. Whether bark is in after that, where it is known.
fn after(part: &str, kept: &mut Record) -> Option<bool> {
    let stands = match extension::looks(part) {
        Look::In(_) => Stands::In,
        Look::Plan(_) => Stands::NotIn,
        Look::NotFound => Stands::NotFound,
        Look::Cannot(_) => return None,
    };
    kept.set(part, stands);
    Some(stands == Stands::In)
}

/// For `bark status`: each agent program that is on this computer now, and that bark was not in when setup last
/// looked. Somebody installed it since, or never said yes. Nothing is started for it: it is what the file says,
/// and looking again or taking bark out ends the line.
pub fn missing() -> String {
    let kept = Record::read();
    let path = std::env::var_os("PATH");
    let lines = AGENTS.iter().filter_map(|agent| {
        let was_out = matches!(kept.of(agent.word)?, Stands::NotIn | Stands::NotFound);
        let word = agent.word;
        (was_out && bark_node::on_path(agent.program, path.as_deref()).is_some()).then(|| {
            format!(
                "bark is not in {} yet: `bark setup {word}` shows what it would add, `bark setup {word} \
                --remove` ends this line.\n",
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

/// What one part said when it was asked, or why it was not asked.
enum Found {
    Said(Look),
    /// It is no part of this bark, or the one that comes with every bark is missing. It is started for nothing.
    Refused(String),
}

fn found(agent: &Agent) -> Option<Found> {
    Some(match extension::part(agent.word)? {
        Ok(()) => Found::Said(extension::looks(agent.word)),
        Err(why) => Found::Refused(why),
    })
}

/// Every agent program that bark knows and has a part for, in the order of the table.
fn all(does: Does, kept: &mut Record) -> Done {
    let mut left = Vec::new();
    let mut is_in = Vec::new();
    let mut plans = Vec::new();
    // Those that `--remove` is passed on to: all whose agent program may be there.
    let mut there = Vec::new();
    for agent in &AGENTS {
        let leaves = |why: &str| eprintln!("bark leaves {} out: {why}", agent.name);
        match found(agent) {
            // A part for another agent program is not there in every bark.
            None => {}
            Some(Found::Refused(why)) => {
                leaves(&why);
                left.push(agent);
            }
            Some(Found::Said(Look::NotFound)) => kept.looked(agent.word, Stands::NotFound),
            Some(Found::Said(Look::Cannot(why))) => {
                // Why it cannot say what it would add is no reason not to take out what it can.
                if does == Does::Remove {
                    there.push(agent);
                } else {
                    leaves(&why);
                    left.push(agent);
                }
            }
            Some(Found::Said(Look::In(line))) => {
                kept.looked(agent.word, Stands::In);
                is_in.push(line);
                there.push(agent);
            }
            Some(Found::Said(Look::Plan(plan))) => {
                kept.looked(agent.word, Stands::NotIn);
                plans.push((agent, plan));
                there.push(agent);
            }
        }
    }
    if left.is_empty() && there.is_empty() {
        // Only now is one that was not found worth a word: there is nothing that setup could do.
        let names: Vec<_> = AGENTS.iter().map(|agent| agent.name).collect();
        let names = names.join(", ");
        return Err(format!("bark finds no agent program that it knows: {names}").into());
    }
    let ended = |well: bool| match well {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    };
    match does {
        Does::Remove => {
            let mut well = left.is_empty();
            for agent in there {
                match extension::waits(agent.word, &["setup", "--remove"]) {
                    Ok(0) => kept.set(agent.word, Stands::NotWanted),
                    Ok(_) => well = false,
                    Err(why) => {
                        eprintln!("bark: {why}");
                        well = false;
                    }
                }
            }
            Ok(ended(well))
        }
        Does::Show => {
            let mut shown = is_in.concat();
            if let [(first, _), rest @ ..] = plans.as_slice() {
                shown += &shows(&plans, !is_in.is_empty());
                shown += match rest {
                    [] => "`bark setup --write` adds what is missing, and `bark setup --remove` takes it out \
                        again.\n"
                        .into(),
                    _ => format!(
                        "`bark setup --write` adds all of it, and `bark setup --remove` takes it out again. \
                        With a name it is only that one: `bark setup {} --write`.\n",
                        first.word
                    ),
                }
                .as_str();
            }
            print(&shown)?;
            Ok(ended(left.is_empty()))
        }
        Does::Write => write(&plans, &is_in, &left, kept).map(ended),
    }
}

/// The plans, each under the name of its agent program if there is more than one. After a line of its own if
/// something stands above them, and with one after each.
fn shows(plans: &[(&Agent, String)], below: bool) -> String {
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
    plans: &[(&Agent, String)],
    is_in: &[String],
    left: &[&Agent],
    kept: &mut Record,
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
        let names: Vec<_> = plans.iter().map(|(agent, _)| agent.name).collect();
        let asked = format!("Add bark to {}? [y/N] ", list(&names));
        print(&(shows(plans, !is_in.is_empty()) + &asked))?;
        let mut answer = String::new();
        // No answer, such as at the end of the input, is no yes.
        let _ = io::stdin().read_line(&mut answer);
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            print("\nNothing changed.\n")?;
            return Ok(false);
        }
    }
    if asks || !is_in.is_empty() {
        print("\n")?;
    }
    let titles = plans.len() > 1;
    let (mut added, mut failed) = (Vec::new(), Vec::new());
    let mut well = left.is_empty();
    for (agent, _) in plans {
        if titles {
            print(&format!("== {}\n\n", agent.name))?;
        }
        let ended = extension::waits(agent.word, &["setup", "--write"]);
        if let Err(why) = &ended {
            eprintln!("bark: {why}");
        }
        let is_in = match ended {
            Ok(0) => {
                kept.set(agent.word, Stands::In);
                true
            }
            _ => {
                well = false;
                // What it was before the yes, where the part cannot say it now.
                after(agent.word, kept).unwrap_or(false)
            }
        };
        match is_in {
            true => added.push(agent.name),
            false => failed.push(*agent),
        }
        if titles {
            print("\n")?;
        }
    }
    let mut sum = Vec::new();
    if titles {
        sum.push(came(&added, &failed));
    }
    match left {
        [] => {}
        [one] => sum.push(format!("{} was left out: its reason is above.", one.name)),
        more => {
            let names: Vec<_> = more.iter().map(|agent| agent.name).collect();
            let names = list(&names);
            sum.push(format!("{names} were left out: their reasons are above."));
        }
    }
    if !sum.is_empty() {
        let above = if titles { "" } else { "\n" };
        print(&format!("{above}{}\n", sum.join(" ")))?;
    }
    Ok(well)
}

/// What came of all the parts together, in one sentence or two.
fn came(added: &[&str], failed: &[&Agent]) -> String {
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
