extern crate dirs;

//
// TODO: Support directory stack
//

use anyhow::{bail, Result};
use clap::Parser;
use dialoguer::{console::Term, FuzzySelect};
use log::debug;
use std::{
    env,
    fs::{self, DirEntry},
    io, path,
};
use std::{fmt, path::PathBuf, process::exit};

fn is_directory(entry: &DirEntry) -> bool {
    if let Ok(t) = entry.file_type() {
        if t.is_dir() {
            true
        } else if t.is_symlink() {
            fs::metadata(entry.path())
                .map(|meta| meta.is_dir())
                .unwrap_or(false)
        } else {
            false
        }
    } else {
        false
    }
}

enum PatternHeader {
    UpLevels(u32),
    Root,
    Cwd,
    Home,
}

fn parse_header(first_char: char) -> (PatternHeader, bool) {
    if first_char.is_digit(10) {
        // Move N steps up the directory tree
        let num_parents = first_char
            .to_string()
            .parse()
            .expect("Unable to parse steps up integer");
        (PatternHeader::UpLevels(num_parents), true)
    } else if first_char == '/' {
        // Start at root
        (PatternHeader::Root, true)
    } else if first_char == '.' {
        // Start at cwd
        (PatternHeader::Cwd, true)
    } else {
        // Start at the home directory
        (PatternHeader::Home, false)
    }
}

fn parse_patterns<I: IntoIterator<Item = char>>(pat_chars: I) -> Vec<String> {
    let mut chars = pat_chars.into_iter().peekable();
    let mut patterns = Vec::new();
    while let Some(new_char) = chars.next() {
        let pattern = if new_char == '/' {
            let mut quoted = String::new();
            while let Some(add_char) = chars.next() {
                if add_char == '/' {
                    break;
                } else {
                    quoted.push(add_char);
                }
            }
            quoted
        } else {
            let mut bare = new_char.to_string().to_lowercase();
            while let Some(&add_char) = chars.peek() {
                if add_char.is_lowercase() || add_char.is_digit(10) {
                    bare.push(add_char);
                    chars.next();
                } else {
                    break;
                }
            }
            bare
        };
        patterns.push(pattern);
    }

    patterns
}

fn clarify<'d, 'p, 'o, D: fmt::Display>(
    current_path: &'d D,
    pattern: &'p str,
    options: Vec<&'o str>,
) -> Result<usize> {
    let selection = FuzzySelect::new()
        .with_prompt(format!(
            "Options for {}  Pattern: / {} /",
            current_path, pattern
        ))
        .default(0)
        .items(&options)
        .interact_opt();
    match selection {
        Ok(Some(selection)) => Ok(selection),
        Ok(None) | Err(_) => exit(-1),
    }
}

fn find_matches<I: IntoIterator<Item = String>, D: fmt::Display>(
    entries: I,
    pattern: &str,
    current_path: &D,
) -> Result<String> {
    let escape = regex::escape(&pattern);
    let pat = regex::RegexBuilder::new(&escape)
        .case_insensitive(true)
        .build()?;
    debug!("Prompt: {:?}, Pattern: {:?}", &pattern, &pat);

    let all_entries = entries.into_iter().collect::<Vec<_>>();
    let matches = all_entries
        .iter()
        .filter_map(|fname| {
            let index_option = pat.find(&fname).map(|m| m.range());
            index_option.map(|idx| (fname.as_str(), idx))
        })
        .collect::<Vec<_>>();

    // First check for total matches (pattern is entire name)
    let total_matches = matches
        .iter()
        .filter(|(fname, range)| range.start == 0 && range.end == fname.len())
        .map(|(fname, _)| *fname)
        .collect::<Vec<_>>();

    if total_matches.len() > 1 {
        let target = clarify(current_path, &pattern, total_matches)?;
        return Ok(target.to_string());
    } else if let Some(target) = total_matches.into_iter().next() {
        debug!("Total Match: {}", target);
        return Ok(target.to_string());
    }

    // Next, check for matches (Pattern is contained continuously)
    let lowest_index = matches.iter().map(|(_, index)| index.start).min();
    let lowest_matches = if let Some(lowest_index) = lowest_index {
        matches
            .into_iter()
            .filter(|(_, index)| index.start == lowest_index)
            .map(|(fname, _)| fname)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };

    if lowest_matches.len() > 1 {
        let target = clarify(current_path, &pattern, lowest_matches)?;
        return Ok(target.to_string());
    } else if let Some(target) = lowest_matches.into_iter().next() {
        debug!("Match: {}", target);
        return Ok(target.to_string());
    }

    // Finally, check for incremental matches

    let mut inc_index = all_entries
        .iter()
        .map(|entry| (entry.as_str(), 0))
        .collect::<Vec<_>>();
    for pattern_char in pattern.chars() {
        let escape = regex::escape(pattern_char.to_string().as_str());
        let pat = regex::RegexBuilder::new(&escape)
            .case_insensitive(true)
            .build()?;
        inc_index = inc_index
            .into_iter()
            .filter_map(|(path, idx)| pat.find_at(path, idx).map(|m| (path, m.range().end)))
            .collect();
        let min_idx = inc_index.iter().map(|(_, idx)| *idx).min();
        if let Some(min_idx) = min_idx {
            inc_index.retain(|(_, idx)| *idx == min_idx);
        } else {
            inc_index.clear();
            break;
        }
    }

    let inc_matches = inc_index
        .into_iter()
        .map(|(path, _)| path)
        .collect::<Vec<_>>();

    if inc_matches.len() > 1 {
        let target = clarify(current_path, &pattern, inc_matches)?;
        return Ok(target.to_string());
    } else if let Some(target) = inc_matches.into_iter().next() {
        debug!("Incremental Match: {}", target);
        return Ok(target.to_string());
    } else {
        bail!("No options")
    }
}

fn generalized_directory_search(pattern: &str, start_dir: PathBuf) -> Result<PathBuf> {
    let mut possibilities = Vec::<PathBuf>::new();
    let pat_chars = pattern.chars().collect::<Vec<_>>();
    let mut progress = vec![(&pat_chars[..], start_dir)];

    while let Some((pat_fragment, cur_dir)) = progress.pop() {
        let read_dir_result = cur_dir.read_dir();
        if let Ok(read_dir) = read_dir_result {
            for entry in read_dir.filter_map(|e| e.ok()) {
                if is_directory(&entry) {
                    let os_name = entry.file_name();
                    let name = os_name.to_string_lossy();
                    let mut start_idx = 0;
                    for (pat_idx, pat_char) in pat_fragment.into_iter().enumerate() {
                        if let Some(next_idx) = name[start_idx..].find(*pat_char) {
                            let mut new_dir = cur_dir.clone();
                            new_dir.push(entry.file_name());
                            if pat_idx + 1 == pat_fragment.len() {
                                possibilities.push(new_dir);
                            } else {
                                progress.push((&pat_fragment[pat_idx + 1..], new_dir));
                            }
                            start_idx += next_idx + 1;
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    let choice = {
        let poss_cows = possibilities
            .iter()
            .map(|pb| pb.to_string_lossy())
            .collect::<Vec<_>>();
        let poss_str = poss_cows
            .iter()
            .map(|cow| cow.as_ref())
            .collect::<Vec<&str>>();
        clarify(&"GDS", pattern, poss_str)?
    };
    Ok(possibilities.swap_remove(choice))
}

#[derive(Parser, Debug)]
#[clap(author, version, about, long_about = None)]
struct Args {
    #[clap(short, long, action)]
    gds: bool,
    #[clap(short, long, value_parser)]
    pattern: String,
}

fn main() -> Result<()> {
    env_logger::init();
    ctrlc::set_handler(move || {
        Term::stderr().show_cursor().unwrap();
    })
    .expect("Error setting Ctrl-C handler");

    let args = Args::parse();

    // Some args means normal mode
    let mut pattern_chars = args.pattern.chars().peekable();
    if let Some(&first) = pattern_chars.peek() {
        let (pattern_header, skip_first) = parse_header(first);
        if skip_first {
            pattern_chars.next();
        }

        let base_dir = match pattern_header {
            PatternHeader::UpLevels(levels) => {
                // Move N steps up the directory tree
                let mut cur_dir = env::current_dir()?;
                for _ in 0..levels {
                    cur_dir.pop();
                }
                cur_dir
            }
            PatternHeader::Root => path::PathBuf::from("/"),
            PatternHeader::Cwd => env::current_dir()?,
            PatternHeader::Home => dirs::home_dir().ok_or(io::Error::new(
                io::ErrorKind::NotFound,
                "Unable to locate a home directory",
            ))?,
        };

        let patterns = parse_patterns(pattern_chars);

        debug!("Patterns parsed: / {} /", patterns.join(" / "));

        let mut current_dir = base_dir;

        for pattern in patterns {
            debug!("Current Dir: {}", current_dir.to_string_lossy());

            let matches = current_dir
                .read_dir()?
                .collect::<Result<Vec<fs::DirEntry>, _>>()?
                .into_iter()
                .filter(|entry| is_directory(&entry))
                .map(|entry| entry.file_name().to_string_lossy().into_owned());

            current_dir.push(find_matches(
                matches,
                pattern.as_str(),
                &current_dir.display(),
            )?);
        }

        println!("{}", current_dir.display());

        Ok(())
    } else {
        // Blank String means don't change directories
        Ok(())
    }
}
