//! Puts the steps and commands of one player into the order in which the player made them, and
//! decides how many of them can happen now.

use std::collections::VecDeque;

use hs_net::message::{MAX_AHEAD, Step};
use hs_sim::movement::{Input, STEPS_PER_TICK};

/// The most commands that wait for a step. If there are more, the first one runs too early.
const MAX_COMMANDS: usize = 64;
/// How many steps a player can catch up on at once if the server was not held up, and how many can
/// be missing before the server goes on without them. Half a second.
const PATIENCE: u32 = 30;

/// Steps are counted in hundredths, because no two clocks run equally fast.
const WHOLE: u32 = 100;
/// What a player gets per tick: 1% more than needed. Otherwise, someone whose clock is a tiny bit
/// too fast would fall behind more and more.
const ALLOWED: u32 = STEPS_PER_TICK * 101;
/// What a player has to do per tick: 5% less than normal. Otherwise, everything that somebody
/// has ever missed would add up.
const EXPECTED: u32 = STEPS_PER_TICK * 95;

#[derive(Debug)]
pub struct Walk<C> {
    /// The number of the last step of the player that has happened, or that came too late.
    done: u64,
    /// The steps after that one, and the number of the last command before each.
    steps: VecDeque<(Input, u64)>,
    commands: VecDeque<Waiting<C>>,
    /// The number of the last command that has run, or is not waited for any more.
    settled: u64,
    /// How many steps the player may still make, in hundredths.
    allowed: u32,
    /// How many steps are missing, in hundredths.
    missing: u32,
    /// Whether the server has made steps without the player since steps are missing. They have no
    /// number, or whatever a player does who comes back would always be a bit too old.
    went_on: bool,
    /// Whole steps that the player may make on top, because the server was held up.
    owed: u32,
}

#[derive(Debug)]
struct Waiting<C> {
    number: u64,
    /// The step that it comes after.
    after: u64,
    command: C,
}

/// What happens next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next<C> {
    Command(C),
    Step(Input),
}

/// No client that works would send this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the steps make no sense")]
pub struct BadSteps;

impl<C> Default for Walk<C> {
    fn default() -> Self {
        Self {
            done: 0,
            steps: VecDeque::new(),
            commands: VecDeque::new(),
            settled: 0,
            allowed: 0,
            missing: 0,
            went_on: false,
            owed: 0,
        }
    }
}

impl<C> Walk<C> {
    pub fn done(&self) -> u64 {
        self.done
    }

    /// Adds the steps that are new. The others have come before. `command` is the number of the last
    /// command before the first one.
    pub fn add_steps(
        &mut self,
        first: u64,
        mut command: u64,
        steps: &[Step],
    ) -> Result<(), BadSteps> {
        let end = first.checked_add(steps.len() as u64).ok_or(BadSteps)?;
        let next = self.done + 1 + self.steps.len() as u64;
        if first > next || end > self.done + 1 + MAX_AHEAD as u64 {
            return Err(BadSteps);
        }
        for (number, step) in (first..).zip(steps) {
            command = command.checked_add(step.commands.into()).ok_or(BadSteps)?;
            if number >= next {
                self.steps.push_back((step.input, command));
            }
        }
        Ok(())
    }

    /// `after` is the number of the step that came before this command.
    pub fn add_command(&mut self, number: u64, after: u64, command: C) -> Result<(), BadSteps> {
        let before = self.commands.back().map_or(0, |waiting| waiting.after);
        if after < before || after > self.done + MAX_AHEAD as u64 {
            return Err(BadSteps);
        }
        self.commands.push_back(Waiting {
            number,
            after,
            command,
        });
        Ok(())
    }

    /// These ticks will never happen, because the server had no time for them. The player has gone
    /// on meanwhile and may catch up, but cannot save that for later.
    pub fn make_up_for(&mut self, ticks: u64) {
        let steps = ticks.saturating_mul(STEPS_PER_TICK.into());
        // Nobody can be further behind than that.
        let steps = steps.min(MAX_AHEAD as u64) as u32;
        self.owed = (self.owed + steps).min(MAX_AHEAD as u32);
    }

    pub fn begin_tick(&mut self) {
        self.allowed = (self.allowed + ALLOWED).min(PATIENCE * WHOLE);
        // Without any new step, the time that passes counts in full. Otherwise, someone who comes
        // back after a while would be late.
        self.missing += match self.steps.is_empty() {
            true => STEPS_PER_TICK * WHOLE,
            false => EXPECTED,
        };
        // If only the network was silent, the player has made steps for the same time. Whatever
        // cannot happen at once would keep everything after it waiting.
        if self.went_on {
            let possible = self.allowed / WHOLE + self.owed;
            let late = self.steps.len().saturating_sub(possible as usize);
            self.steps.drain(..late);
            self.done += late as u64;
        }
    }

    /// The command that happens next, unless that is a step.
    pub fn next_command(&self) -> Option<&C> {
        let is_full = self.commands.len() > MAX_COMMANDS;
        let is_due = |waiting: &&Waiting<C>| is_full || waiting.after <= self.done;
        let next = self.commands.front().filter(is_due);
        next.map(|waiting| &waiting.command)
    }

    /// What happens next in this tick, if anything.
    pub fn next(&mut self) -> Option<Next<C>> {
        if self.next_command().is_some() {
            let Waiting {
                number, command, ..
            } = self.commands.pop_front().expect("it was just there");
            self.settled = self.settled.max(number);
            return Some(Next::Command(command));
        }

        let goes_on = self.missing > PATIENCE * WHOLE;
        if self.steps.is_empty() {
            self.owed = 0;
        }
        if self.allowed < WHOLE {
            return None;
        }
        let input = match self.steps.front() {
            Some((_, command)) if *command > self.settled && !goes_on => return None,
            Some((input, command)) => {
                self.settled = self.settled.max(*command);
                self.done += 1;
                *input
            }
            None if goes_on => {
                self.went_on = true;
                Input::default()
            }
            None => return None,
        };
        self.steps.pop_front();
        match self.owed {
            0 => self.allowed -= WHOLE,
            _ => self.owed -= 1,
        }
        self.missing = self.missing.saturating_sub(WHOLE);
        self.went_on &= self.missing > 0;
        Some(Next::Step(input))
    }
}

#[cfg(test)]
mod tests {
    use hs_core::rng::{Rng, Seed};

    use super::*;

    const STAY: Input = Input {
        toward: [0; 2],
        jump: false,
        crouch: false,
        sprint: false,
        drop: false,
    };

    /// Different for every number, so that mistakes show up.
    fn input(number: u64) -> Input {
        Input {
            toward: [(number % 100) as i8 + 1, (number / 100 % 100) as i8],
            ..STAY
        }
    }

    fn step(number: u64, commands: u32) -> Step {
        let input = input(number);
        Step { input, commands }
    }

    /// Everything that can happen in this tick.
    fn tick(walk: &mut Walk<u64>) -> Vec<Next<u64>> {
        walk.begin_tick();
        std::iter::from_fn(|| walk.next()).collect()
    }

    /// Steps from some number on, without any commands.
    fn steps(first: u64, count: u64) -> Vec<Step> {
        (first..first + count).map(|n| step(n, 0)).collect()
    }

    /// The numbers of the steps, or `None` where the server went on without the player.
    fn numbers(next: &[Next<u64>], first: u64) -> Vec<Option<u64>> {
        let steps = next.iter().zip(first..).map(|(next, number)| match next {
            Next::Step(found) if *found == input(number) => Some(number),
            Next::Step(found) if *found == STAY => None,
            other => panic!("unexpected: {other:?}"),
        });
        steps.collect()
    }

    /// A message on its way, and when it arrives.
    type Late<T> = VecDeque<(u64, T)>;

    /// Takes out everything that has arrived.
    fn arrived<T>(late: &mut Late<T>, now: u64) -> Vec<T> {
        let mut here = vec![];
        for _ in 0..late.len() {
            let (at, message) = late.pop_front().unwrap();
            match at <= now {
                true => here.push(message),
                false => late.push_back((at, message)),
            }
        }
        here
    }

    #[test]
    fn everything_happens_in_the_order_in_which_it_was_made() {
        for seed in 0..300 {
            let mut rng = Rng::new(Seed(seed));
            let mut walk = Walk::default();
            let mut made = vec![];
            let mut happened = vec![];
            // Every step since the last one that the client knows to be done.
            let mut open: VecDeque<(u64, u64, Step)> = VecDeque::new();
            let mut quick: Late<(u64, u64, Vec<Step>)> = VecDeque::new();
            let mut reliable: Late<(u64, u64)> = VecDeque::new();
            let mut confirmed: Late<u64> = VecDeque::new();
            let (mut number, mut command, mut last_reliable) = (0, 0, 0);
            for now in 0..872 {
                for _ in 0..if now < 860 { 2 } else { 0 } {
                    let commands = [0, 0, 0, 0, 0, 0, 1, 3][rng.below(8) as usize];
                    let before = command;
                    for _ in 0..commands {
                        command += 1;
                        made.push(Next::Command(command));
                        // Some of these take a lot longer, and then all others wait.
                        let delay = if rng.below(10) == 0 { 10 } else { rng.below(4) };
                        last_reliable = last_reliable.max(now + u64::from(delay));
                        reliable.push_back((last_reliable, (number, command)));
                    }
                    number += 1;
                    made.push(Next::Step(input(number)));
                    open.push_back((number, before, step(number, commands)));
                    // Some get lost, and some are overtaken by others.
                    if rng.below(5) > 0 {
                        let all = open.iter().map(|(.., step)| *step).collect();
                        let at = now + u64::from(rng.below(6));
                        quick.push_back((at, (open[0].0, open[0].1, all)));
                    }
                }
                for (first, command, steps) in arrived(&mut quick, now) {
                    walk.add_steps(first, command, &steps).unwrap();
                }
                for (after, command) in arrived(&mut reliable, now) {
                    walk.add_command(command, after, command).unwrap();
                }
                happened.extend(tick(&mut walk));
                confirmed.push_back((now + u64::from(rng.below(4)), walk.done()));
                for done in arrived(&mut confirmed, now) {
                    open.retain(|(number, ..)| *number > done);
                }
            }
            assert!(happened.len() > made.len() * 9 / 10, "{seed}");
            assert_eq!(happened, made[..happened.len()], "{seed}");
        }
    }

    #[test]
    fn a_command_waits_for_its_step_and_a_step_for_its_commands() {
        let mut walk = Walk::default();
        walk.add_command(1, 2, 7).unwrap();
        assert_eq!(tick(&mut walk), []);
        walk.add_steps(1, 0, &[step(1, 0), step(2, 0), step(3, 2), step(4, 0)])
            .unwrap();
        let mut all = tick(&mut walk);
        all.extend(tick(&mut walk));
        let before = [Next::Step(input(1)), Next::Step(input(2)), Next::Command(7)];
        assert_eq!(all, before);
        walk.add_command(2, 2, 8).unwrap();
        let after = [Next::Command(8), Next::Step(input(3)), Next::Step(input(4))];
        assert_eq!(tick(&mut walk), after);
        assert_eq!(walk.done(), 4);
        // Nothing has to be made up for a command that belongs to the last step.
        walk.add_command(3, 4, 9).unwrap();
        assert_eq!(tick(&mut walk), [Next::Command(9)]);
    }

    #[test]
    fn a_fast_client_gets_one_percent_and_half_a_second() {
        let mut walk = Walk::default();
        let mut made = 0;
        for time in 1..=3000u64 {
            // Twice as fast, as far as that is possible.
            made = (made + 4).min(walk.done() + MAX_AHEAD as u64);
            let first = walk.done() + 1;
            let new = steps(first, made + 1 - first);
            walk.add_steps(first, 0, &new).unwrap();
            let count = tick(&mut walk).len() as u64;
            assert!(count <= 30);
            assert!(walk.done() <= time * 202 / 100, "{time}");
        }
        assert!(walk.done() >= 6050);
        // After a gap, 30 steps are possible at once, but no more.
        let mut walk = Walk::default();
        for _ in 0..12 {
            assert_eq!(tick(&mut walk), []);
        }
        walk.add_steps(1, 0, &steps(1, 120)).unwrap();
        assert_eq!(tick(&mut walk).len(), 26);
        assert_eq!(tick(&mut walk).len(), 2);
        // Someone who was slow for a long time has not saved up any more either.
        let mut walk = Walk::default();
        for _ in 0..3000 {
            let next = walk.done() + 1;
            walk.add_steps(next, 0, &steps(next, 2)).unwrap();
            assert_eq!(tick(&mut walk).len(), 2);
        }
        let next = walk.done() + 1;
        walk.add_steps(next, 0, &steps(next, 120)).unwrap();
        assert_eq!(tick(&mut walk).len(), 30);
    }

    #[test]
    fn without_a_word_from_the_client_the_server_goes_on() {
        let mut walk = Walk::default();
        let first = (1..).find(|_| !tick(&mut walk).is_empty()).unwrap();
        assert_eq!(first, 16, "half a second");
        let mut made = 0;
        for _ in 0..300 {
            let next = tick(&mut walk);
            assert!(next.iter().all(|next| *next == Next::Step(STAY)));
            made += next.len();
        }
        assert!((560..=600).contains(&made), "{made}");
        assert_eq!(walk.done(), 0, "the client has done nothing yet");

        // If its computer was held up, everything counts that it does from now on.
        for number in [1, 3, 5] {
            walk.add_steps(number, 0, &steps(number, 2)).unwrap();
            let next = tick(&mut walk);
            assert_eq!(numbers(&next, number), [Some(number), Some(number + 1)]);
        }
    }

    #[test]
    fn what_comes_after_a_silence_is_too_late_except_for_the_end() {
        for (ticks, late) in [(15, 0), (16, 2), (40, 50), (60, 90), (300, 90)] {
            let mut walk = Walk::default();
            (0..ticks).for_each(|_| _ = tick(&mut walk));
            // Only the network was silent, so the client has made all of these steps.
            let made = (ticks * 2).min(MAX_AHEAD as u64);
            walk.add_steps(1, 0, &steps(1, made)).unwrap();
            let next = tick(&mut walk);
            let expected: Vec<_> = (late + 1..=made).map(Some).collect();
            assert_eq!(numbers(&next, late + 1), expected, "{ticks}");
            assert_eq!(walk.done(), made);
        }

        // If the server was held up as well, that much more can happen at once.
        let mut walk = Walk::default();
        (0..60).for_each(|_| _ = tick(&mut walk));
        walk.make_up_for(10);
        walk.add_steps(1, 0, &steps(1, 120)).unwrap();
        let expected: Vec<_> = (71..=120).map(Some).collect();
        assert_eq!(numbers(&tick(&mut walk), 71), expected);
    }

    #[test]
    fn a_silence_is_forgiven_at_some_point() {
        let mut walk = Walk::default();
        (0..60).for_each(|_| _ = tick(&mut walk));
        // As many as normal, for ten seconds.
        for _ in 0..300 {
            let next = walk.done() + 1;
            walk.add_steps(next, 0, &steps(next, 2)).unwrap();
            assert_eq!(tick(&mut walk).len(), 2);
        }
        // Then nothing is left out any more, even if it has to wait.
        let first = walk.done() + 1;
        walk.add_steps(first, 0, &steps(first, 100)).unwrap();
        let expected: Vec<_> = (first..first + 30).map(Some).collect();
        assert_eq!(numbers(&tick(&mut walk), first), expected);
    }

    #[test]
    fn a_little_now_and_then_is_not_enough_to_stay_in_the_air() {
        let mut walk = Walk::default();
        let mut happened = 0;
        for time in 0..600u64 {
            if time % 14 == 0 {
                let next = walk.done() + 1;
                walk.add_steps(next, 0, &steps(next, 1)).unwrap();
            }
            happened += tick(&mut walk).len() as u64;
            assert!(happened + 32 >= time * 190 / 100, "{time}");
        }
    }

    #[test]
    fn clocks_do_not_have_to_run_equally_fast() {
        for speed in [0.9995, 1.0, 1.0005, 0.96, 1.009] {
            let mut walk = Walk::default();
            let mut most = 0;
            for time in 0..36_000u64 {
                let made = (time as f64 * 2.0 * speed) as u64;
                let first = walk.done() + 1;
                if made >= first {
                    walk.add_steps(first, 0, &steps(first, made + 1 - first))
                        .unwrap();
                }
                let next = tick(&mut walk);
                assert!(
                    numbers(&next, first).iter().all(Option::is_some),
                    "{speed} {time}"
                );
                most = most.max(made.saturating_sub(walk.done()));
            }
            assert!(most <= 2, "{speed}: {most} behind");
        }
    }

    #[test]
    fn a_long_gap_leaves_nothing_behind() {
        let mut walk = Walk::default();
        let mut open = 0..0;
        for time in 1..200u64 {
            let first = walk.done() + 1;
            open = first.min(time * 2)..time * 2 + 1;
            // Nothing arrives for a second and a half.
            if !(50..95).contains(&time) {
                let all: Vec<_> = open.clone().map(|n| step(n, 0)).collect();
                walk.add_steps(open.start, 0, &all).unwrap();
            }
            tick(&mut walk);
        }
        assert!(open.end - 1 - walk.done() <= 2, "{open:?} {}", walk.done());
    }

    #[test]
    fn time_that_the_server_has_lost_is_made_up_for_once() {
        let ahead = MAX_AHEAD as u64;
        let mut walk = Walk::default();
        // Several times what can be made up for.
        for _ in 0..3 {
            walk.make_up_for(1000);
        }
        walk.add_steps(1, 0, &steps(1, ahead)).unwrap();
        assert_eq!(tick(&mut walk).len() as u64, ahead);
        // Nothing is left of it, even though this client makes far too many.
        let fair = |ticks: u64| ticks * u64::from(STEPS_PER_TICK) + u64::from(PATIENCE) + 1;
        for time in 1..100 {
            let first = walk.done() + 1;
            walk.add_steps(first, 0, &steps(first, ahead)).unwrap();
            tick(&mut walk);
            assert!(walk.done() <= ahead + fair(time) + time / 40, "{time}");
        }

        // Whoever has nothing to make up for cannot keep it for later.
        let mut walk = Walk::default();
        walk.make_up_for(30);
        walk.add_steps(1, 0, &steps(1, 2)).unwrap();
        assert_eq!(tick(&mut walk).len(), 2);
        walk.add_steps(3, 0, &steps(3, ahead)).unwrap();
        assert!(tick(&mut walk).len() < 5);

        // Two steps for each tick, and the ones of this tick.
        let mut walk = Walk::default();
        walk.make_up_for(10);
        walk.add_steps(1, 0, &steps(1, ahead)).unwrap();
        assert_eq!(tick(&mut walk).len(), 22);
    }

    #[test]
    fn nobody_can_hoard_the_time_that_the_server_has_lost() {
        let mut walk = Walk::default();
        // Everything waits for a command, and the last steps for another one.
        let mut new = steps(1, MAX_AHEAD as u64);
        new[100].commands = 1;
        walk.add_steps(1, 1, &new).unwrap();
        for _ in 0..10 {
            walk.make_up_for(1000);
            assert_eq!(tick(&mut walk), []);
        }
        walk.add_command(1, 0, 1).unwrap();
        assert_eq!(tick(&mut walk).len(), 1 + 100);
        walk.add_command(2, 100, 2).unwrap();
        walk.add_steps(121, 2, &steps(121, 100)).unwrap();
        // What is left is 20 steps, and the half second that everyone can save up.
        let next = tick(&mut walk).len() as u32;
        assert!(next <= 1 + 20 + PATIENCE, "{next}");
    }

    #[test]
    fn a_command_that_never_comes_is_not_waited_for_forever() {
        let mut walk = Walk::default();
        let mut waited = 0;
        for time in 0..60u64 {
            let first = walk.done() + 1;
            let made = (time * 2).min(walk.done() + MAX_AHEAD as u64);
            let new: Vec<_> = (first..=made)
                .map(|n| step(n, u32::from(n == 11)))
                .collect();
            let command = u64::from(first > 11);
            walk.add_steps(first, command, &new).unwrap();
            let next = tick(&mut walk);
            assert!(numbers(&next, first).iter().all(Option::is_some));
            waited += u32::from(walk.done() == 10);
        }
        assert!((14..=18).contains(&waited), "{waited} ticks");
        assert!(walk.done() >= 115, "{}", walk.done());
        // It is late, but it still counts.
        walk.add_command(1, 10, 1).unwrap();
        assert_eq!(tick(&mut walk)[0], Next::Command(1));
    }

    #[test]
    fn after_a_gap_steps_wait_for_their_commands_again() {
        let mut walk = Walk::default();
        (0..60).for_each(|_| _ = tick(&mut walk));
        // The step after the first command is one of those that come too late.
        let mut new = steps(1, 100);
        new[5].commands = 1;
        walk.add_steps(1, 0, &new).unwrap();
        assert_eq!(tick(&mut walk).len(), 30);
        walk.add_command(1, 5, 1).unwrap();
        for first in [101, 103, 105] {
            walk.add_steps(first, 1, &steps(first, 2)).unwrap();
            tick(&mut walk);
        }
        assert_eq!(walk.done(), 106);
        walk.add_steps(107, 1, &[step(107, 0), step(108, 1)])
            .unwrap();
        for _ in 0..5 {
            tick(&mut walk);
        }
        assert_eq!(walk.done(), 107, "the last one has to wait");
        walk.add_command(2, 107, 2).unwrap();
        let next = [Next::Command(2), Next::Step(input(108))];
        assert_eq!(tick(&mut walk), next);
    }

    #[test]
    fn too_many_commands_do_not_wait() {
        let mut walk = Walk::default();
        for command in 1..=70 {
            walk.add_command(command, 50, command).unwrap();
        }
        let early: Vec<_> = (1..=6).map(Next::Command).collect();
        assert_eq!(tick(&mut walk), early);
        // The steps know that these have already happened.
        let mut new = steps(1, 60);
        new[50].commands = 70;
        walk.add_steps(1, 0, &new).unwrap();
        let rest: Vec<_> = (0..40).flat_map(|_| tick(&mut walk)).collect();
        let command = rest.iter().position(|next| *next == Next::Command(7));
        assert_eq!(command, Some(50));
        assert_eq!(rest[50 + 64], Next::Step(input(51)));
    }

    #[test]
    fn nonsense_is_refused() {
        let ahead = MAX_AHEAD as u64;
        let mut walk = Walk::<u64>::default();
        let mut add = |first, count| walk.add_steps(first, 0, &steps(1, count)).is_ok();
        assert!(add(1, ahead) && add(1, 0) && add(0, 5) && add(ahead, 1));
        assert!(!add(1, ahead + 1), "too far ahead");
        assert!(!add(2, ahead), "too far ahead");
        assert!(!add(u64::MAX, 1) && !add(u64::MAX, 2), "too high");
        let mut walk = Walk::<u64>::default();
        walk.add_steps(1, 0, &steps(1, 3)).unwrap();
        assert_eq!(
            walk.add_steps(5, 0, &steps(5, 1)),
            Err(BadSteps),
            "one is missing"
        );
        assert!(walk.add_steps(4, 0, &steps(4, 1)).is_ok());
        let endless = [step(5, 1)];
        assert_eq!(walk.add_steps(5, u64::MAX, &endless), Err(BadSteps));
        assert!(walk.add_command(1, ahead, 1).is_ok());
        assert_eq!(walk.add_command(2, ahead + 1, 1), Err(BadSteps));
        let backwards = walk.add_command(2, ahead - 1, 1);
        assert_eq!(backwards, Err(BadSteps));
    }
}
