//! Zero-dependency built-in pixel game (`retro-snake`) for the Mitsuro plugin dock.
//!
//! Renders a crisp 160x120 RGBA framebuffer through the exact same Kitty Graphics
//! / Unicode half-block pipeline used by LibRetro emulators and community plugins,
//! so the bottom dock is immediately interactive out of the box.

use std::collections::VecDeque;

use crossterm::event::{KeyCode, KeyEvent};

use super::gamepad::{GamepadButton, GamepadEvent};
use super::graphics::PluginFrame;

const GRID_W: i32 = 20;
const GRID_H: i32 = 15;
const CELL_PX: usize = 8;
const FRAME_W: u32 = (GRID_W as u32) * (CELL_PX as u32);
const FRAME_H: u32 = (GRID_H as u32) * (CELL_PX as u32);
const STEP_INTERVAL_MS: u32 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    fn delta(self) -> (i32, i32) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }

    fn is_opposite(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Up, Self::Down)
                | (Self::Down, Self::Up)
                | (Self::Left, Self::Right)
                | (Self::Right, Self::Left)
        )
    }
}

pub struct RetroSnake {
    snake: VecDeque<(i32, i32)>,
    dir: Direction,
    queued_dir: Direction,
    food: (i32, i32),
    score: u32,
    best: u32,
    paused: bool,
    focused: bool,
    game_over: bool,
    accum_ms: u32,
    rng_state: u64,
    frame: PluginFrame,
}

impl Default for RetroSnake {
    fn default() -> Self {
        Self::new()
    }
}

impl RetroSnake {
    pub fn new() -> Self {
        let mut game = Self {
            snake: VecDeque::new(),
            dir: Direction::Right,
            queued_dir: Direction::Right,
            food: (14, 7),
            score: 0,
            best: 0,
            paused: false,
            focused: false,
            game_over: false,
            accum_ms: 0,
            rng_state: 0x5EED_CAFE_1337_BEEF,
            frame: PluginFrame::from_rgba(
                vec![0; (FRAME_W as usize) * (FRAME_H as usize) * 4],
                FRAME_W,
                FRAME_H,
            ),
        };
        game.reset();
        game
    }

    pub fn reset(&mut self) {
        self.snake.clear();
        self.snake.push_back((8, 7));
        self.snake.push_back((7, 7));
        self.snake.push_back((6, 7));
        self.dir = Direction::Right;
        self.queued_dir = Direction::Right;
        self.score = 0;
        self.paused = false;
        self.game_over = false;
        self.accum_ms = 0;
        self.spawn_food();
        self.redraw_frame();
    }

    pub fn set_focused(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            self.redraw_frame();
        }
    }

    pub fn is_active_ticking(&self) -> bool {
        self.focused && !self.paused && !self.game_over
    }

    pub fn is_paused(&self) -> bool {
        self.paused || !self.focused
    }

    pub fn toggle_pause(&mut self) {
        if self.game_over {
            self.reset();
        } else {
            self.paused = !self.paused;
            self.redraw_frame();
        }
    }

    pub fn frame(&self) -> &PluginFrame {
        &self.frame
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Up | KeyCode::Char('w' | 'W' | 'k' | 'K') => {
                self.set_direction(Direction::Up);
                self.paused = false;
                true
            }
            KeyCode::Down | KeyCode::Char('s' | 'S' | 'j' | 'J') => {
                self.set_direction(Direction::Down);
                self.paused = false;
                true
            }
            KeyCode::Left | KeyCode::Char('a' | 'A' | 'h' | 'H') => {
                self.set_direction(Direction::Left);
                self.paused = false;
                true
            }
            KeyCode::Right | KeyCode::Char('d' | 'D' | 'l' | 'L') => {
                self.set_direction(Direction::Right);
                self.paused = false;
                true
            }
            KeyCode::Char(' ' | 'p' | 'P') => {
                if self.game_over {
                    self.reset();
                } else {
                    self.paused = !self.paused;
                    self.redraw_frame();
                }
                true
            }
            KeyCode::Char('r' | 'R') | KeyCode::Enter if self.game_over => {
                self.reset();
                true
            }
            KeyCode::Char('r' | 'R') => {
                self.reset();
                true
            }
            _ => false,
        }
    }

    pub fn handle_gamepad(&mut self, event: GamepadEvent) -> bool {
        if !event.pressed {
            return false;
        }
        match event.button {
            GamepadButton::Up => {
                self.set_direction(Direction::Up);
                self.paused = false;
                true
            }
            GamepadButton::Down => {
                self.set_direction(Direction::Down);
                self.paused = false;
                true
            }
            GamepadButton::Left => {
                self.set_direction(Direction::Left);
                self.paused = false;
                true
            }
            GamepadButton::Right => {
                self.set_direction(Direction::Right);
                self.paused = false;
                true
            }
            GamepadButton::Start | GamepadButton::Pause => {
                self.toggle_pause();
                true
            }
            GamepadButton::A if self.game_over => {
                self.reset();
                true
            }
            _ => false,
        }
    }

    pub fn score_summary(&self) -> String {
        if self.game_over {
            format!("GAME OVER · Score {} (best {})", self.score, self.best)
        } else if self.paused || !self.focused {
            format!("Paused · Score {} (best {})", self.score, self.best)
        } else {
            format!("Score {} (best {})", self.score, self.best)
        }
    }

    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if self.paused || self.game_over {
            return false;
        }
        self.accum_ms = self.accum_ms.saturating_add(dt_ms);
        let speed = STEP_INTERVAL_MS.saturating_sub((self.score * 3).min(55));
        if self.accum_ms < speed {
            return false;
        }
        self.accum_ms %= speed;
        self.step();
        self.redraw_frame();
        true
    }

    fn set_direction(&mut self, next: Direction) {
        if !self.dir.is_opposite(next) {
            self.queued_dir = next;
        }
    }

    fn step(&mut self) {
        self.dir = self.queued_dir;
        let Some(&(hx, hy)) = self.snake.front() else {
            return;
        };
        let (dx, dy) = self.dir.delta();
        let nx = hx + dx;
        let ny = hy + dy;

        if nx <= 0 || nx >= GRID_W - 1 || ny <= 0 || ny >= GRID_H - 1 {
            self.game_over = true;
            return;
        }
        let eating = (nx, ny) == self.food;
        let check_len = if eating {
            self.snake.len()
        } else {
            self.snake.len().saturating_sub(1)
        };
        if self
            .snake
            .iter()
            .take(check_len)
            .any(|&seg| seg == (nx, ny))
        {
            self.game_over = true;
            return;
        }

        self.snake.push_front((nx, ny));
        if eating {
            self.score += 1;
            if self.score > self.best {
                self.best = self.score;
            }
            self.spawn_food();
        } else {
            self.snake.pop_back();
        }
    }

    fn spawn_food(&mut self) {
        for _ in 0..64 {
            self.rng_state = self
                .rng_state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let x = 1 + ((self.rng_state >> 32) as i32).abs() % (GRID_W - 2);
            let y = 1 + ((self.rng_state >> 16) as i32).abs() % (GRID_H - 2);
            if !self.snake.contains(&(x, y)) {
                self.food = (x, y);
                return;
            }
        }
        for y in 1..(GRID_H - 1) {
            for x in 1..(GRID_W - 1) {
                if !self.snake.contains(&(x, y)) {
                    self.food = (x, y);
                    return;
                }
            }
        }
    }

    fn redraw_frame(&mut self) {
        let len = (FRAME_W as usize) * (FRAME_H as usize) * 4;
        let pixels = std::sync::Arc::make_mut(&mut self.frame.pixels);
        if pixels.len() != len {
            pixels.resize(len, 0);
        }
        // Mitsuro night-indigo background with subtle checkerboard grid.
        for gy in 0..GRID_H {
            for gx in 0..GRID_W {
                let is_wall = gx == 0 || gy == 0 || gx == GRID_W - 1 || gy == GRID_H - 1;
                let color = if is_wall {
                    if self.game_over {
                        [140, 48, 68, 255]
                    } else {
                        [68, 56, 108, 255]
                    }
                } else if (gx + gy) % 2 == 0 {
                    [18, 17, 28, 255]
                } else {
                    [23, 21, 35, 255]
                };
                fill_cell(pixels, gx, gy, 0, color);
            }
        }

        // Golden honeycomb food with bright core.
        fill_cell(pixels, self.food.0, self.food.1, 1, [242, 176, 53, 255]);
        fill_cell(pixels, self.food.0, self.food.1, 2, [255, 224, 130, 255]);

        // Snake segments (bright lavender head, vibrant violet-mint body).
        for (idx, &(sx, sy)) in self.snake.iter().enumerate() {
            let color = if self.game_over {
                [214, 88, 104, 255]
            } else if idx == 0 {
                [198, 160, 255, 255]
            } else if idx % 2 == 0 {
                [132, 214, 168, 255]
            } else {
                [102, 188, 146, 255]
            };
            let inset = if idx == 0 { 0 } else { 1 };
            fill_cell(pixels, sx, sy, inset, color);
        }

        // Pause dim wash.
        if (self.paused || !self.focused) && !self.game_over {
            for px in pixels.as_chunks_mut::<4>().0 {
                px[0] = (u16::from(px[0]) * 6 / 10) as u8;
                px[1] = (u16::from(px[1]) * 6 / 10) as u8;
                px[2] = (u16::from(px[2]) * 6 / 10) as u8;
            }
        }

        self.frame.bump_id();
    }
}

fn fill_cell(pixels: &mut [u8], gx: i32, gy: i32, inset: usize, rgba: [u8; 4]) {
    let base_x = (gx as usize) * CELL_PX;
    let base_y = (gy as usize) * CELL_PX;
    for py in inset..(CELL_PX - inset) {
        for px in inset..(CELL_PX - inset) {
            let x = base_x + px;
            let y = base_y + py;
            let idx = (y * (FRAME_W as usize) + x) * 4;
            pixels[idx..idx + 4].copy_from_slice(&rgba);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn retro_snake_advances_and_renders_valid_rgba_frame() {
        let mut game = RetroSnake::new();
        game.set_focused(true);
        assert_eq!(game.frame().width, FRAME_W);
        assert_eq!(game.frame().height, FRAME_H);
        let initial_head = *game.snake.front().unwrap();
        assert!(game.tick(STEP_INTERVAL_MS));
        assert_ne!(*game.snake.front().unwrap(), initial_head);

        game.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(!game.is_active_ticking());
        assert!(!game.tick(STEP_INTERVAL_MS));
    }
}
