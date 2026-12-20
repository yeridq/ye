use crate::mcp::install::{self, CLIENTS, Command, Status};
use crossterm::event::KeyCode;

pub(super) struct Panel {
    pub selected: usize,
    pub clients: [Result<Status, String>; 2],
    pub confirm: bool,
    pub message: String,
    pub failed: bool,
}

impl Panel {
    pub fn open() -> Self {
        let clients = CLIENTS.map(|agent| install::status(agent).map_err(|e| e.to_string()));
        let selected = clients
            .iter()
            .position(|s| *s == Ok(Status::Ready))
            .unwrap_or(0);
        Self {
            clients,
            selected,
            confirm: false,
            message: String::new(),
            failed: false,
        }
    }

    pub fn select(&mut self, row: usize) {
        if self.selected != row {
            self.confirm = false;
            self.selected = row;
            self.message.clear();
            self.failed = false;
        }
    }

    fn execute(&mut self, command: Command) {
        let result = install::run(&command);
        let row = self.selected;
        *self = Self::open();
        self.selected = row;
        self.message = match result {
            Ok(report) => report.text.lines().next().unwrap_or_default().to_owned(),
            Err(err) => {
                self.failed = true;
                format!("{err:#}")
            }
        };
    }

    pub fn key(&mut self, key: KeyCode) -> bool {
        match key {
            KeyCode::Esc if self.confirm => self.confirm = false,
            KeyCode::Esc => return true,
            KeyCode::Up | KeyCode::Down | KeyCode::Tab => self.select(1 - self.selected),
            KeyCode::F(5) => {
                let row = self.selected;
                *self = Self::open();
                self.selected = row;
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                let agent = Some(CLIENTS[self.selected]);
                self.message.clear();
                self.failed = false;
                match &self.clients[self.selected] {
                    Ok(Status::Ready | Status::Missing) => self.execute(Command::Install { agent }),
                    Ok(Status::Installed) if self.confirm => {
                        self.execute(Command::Uninstall { agent })
                    }
                    Ok(Status::Installed) => self.confirm = true,
                    Ok(Status::Custom) => {
                        self.failed = true;
                        self.message = "Another server uses the name ye. No changes made.".into();
                    }
                    Err(err) => {
                        self.failed = true;
                        self.message = err.clone();
                    }
                }
            }
            _ => {}
        }
        false
    }
}
