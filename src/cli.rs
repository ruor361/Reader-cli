use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "reader",
    version,
    about = "Read EPUB, TXT, and text-based PDF books in your terminal",
    subcommand_precedence_over_arg = true
)]
pub struct Cli {
    #[arg(value_name = "FILE", num_args = 1.., trailing_var_arg = true)]
    pub file: Vec<String>,

    /// Launch directly in Agent Terminal mode (coding-agent simulation).
    #[arg(short = 'a', long = "agent", visible_alias = "discreet", global = true)]
    pub agent: bool,

    /// Number of rows reserved for activity in Agent Terminal mode.
    #[arg(long = "agent-lines", visible_alias = "discreet-lines", global = true)]
    pub agent_lines: Option<u16>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

impl Cli {
    pub fn file_path(&self) -> Option<PathBuf> {
        (!self.file.is_empty()).then(|| PathBuf::from(self.file.join(" ")))
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Set up CWA, local downloads and progress sync, then open the shelf.
    Setup,
    /// Import one book into the managed bookshelf.
    #[command(name = "import", visible_alias = "add")]
    Import {
        file: PathBuf,
        /// Open the book immediately after importing it.
        #[arg(long)]
        open: bool,
    },
    List,
    /// Exchange reading positions with Calibre-Web Automated over HTTPS.
    Kosync {
        #[command(subcommand)]
        command: KosyncCommand,
    },
    /// Browse or configure a Calibre-Web OPDS bookshelf.
    Network {
        #[command(subcommand)]
        command: Option<NetworkCommand>,
    },
    Open {
        book: String,
    },
    Resume,
    Remove {
        book: String,
        #[arg(long)]
        delete_file: bool,
    },
    Bookmark {
        #[command(subcommand)]
        command: BookmarkCommand,
    },
    Search {
        book: String,
        query: String,
    },
    /// Export raw reading events.
    Export {
        #[arg(value_name = "BOOK")]
        book: Option<String>,
        #[arg(long, value_enum, default_value_t = ExportFormat::Json)]
        format: ExportFormat,
        #[arg(long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Reconcile the managed bookshelf. This is the short form of
    /// `reader shelf refresh`.
    Refresh {
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,
    },
    Shelf {
        #[command(subcommand)]
        command: Option<ShelfCommand>,
    },
}

#[derive(Debug, Subcommand)]
pub enum KosyncCommand {
    /// Enable startup, periodic and exit sync (default 60 seconds), or disable it.
    Auto {
        #[arg(long,value_name="SECONDS",value_parser=clap::value_parser!(u64).range(10..=86400),conflicts_with="off")]
        interval: Option<u64>,
        #[arg(long)]
        off: bool,
    },
    /// Check authentication without changing any progress.
    Check,
    /// Compare local and remote positions.
    Status { book: String },
    /// Apply a remote position to the local journal.
    Pull {
        book: String,
        /// Allow moving local progress backwards.
        #[arg(long)]
        force: bool,
    },
    /// Publish the local position after comparing the server's current position.
    Push {
        book: String,
        /// Allow replacing a later remote position.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum NetworkCommand {
    /// Verify and save the configured account in Windows Credential Manager.
    #[cfg(windows)]
    Login {
        /// Verify only the saved Windows credential, without prompting or saving.
        #[arg(long)]
        check: bool,
    },
    /// Forget the Windows credential for this server and account.
    #[cfg(windows)]
    Logout,
    /// Save the server address and optional username / private CA (never a password).
    Configure {
        url: String,
        #[arg(long)]
        username: Option<String>,
        #[arg(long)]
        ca_certificate: Option<PathBuf>,
        /// Use this .env credential file from any working directory.
        #[arg(long)]
        env_file: Option<PathBuf>,
    },
    /// Start the shelf with the local library again.
    Off,
    /// List the ordinary and magic shelves visible to this account.
    Shelves,
    /// Choose a persistent shelf by key or unique name.
    Select { shelf: String },
    /// Print the selected shelf. Override with all, new, rated, or a shelf key.
    List {
        #[arg(long)]
        shelf: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum BookmarkCommand {
    Add { book: String, label: String },
    List { book: String },
    Goto { book: String, bookmark: String },
    Delete { book: String, bookmark: String },
}

#[derive(Debug, Subcommand)]
pub enum ShelfCommand {
    /// Reconcile the bookshelf directory, per-book sidecar JSONs, and
    /// `library.json`. Passing DIR also saves it as the managed bookshelf.
    Refresh {
        #[arg(value_name = "DIR")]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ExportFormat {
    Json,
    Csv,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_direct_file_open() {
        let cli = Cli::parse_from(["reader", "book.txt"]);
        assert_eq!(cli.file_path(), Some(PathBuf::from("book.txt")));
        assert!(!cli.agent);
        assert!(cli.command.is_none());
    }

    #[test]
    fn parses_agent_flag() {
        let cli1 = Cli::parse_from(["reader", "--agent", "book.txt"]);
        assert_eq!(cli1.file_path(), Some(PathBuf::from("book.txt")));
        assert!(cli1.agent);

        let cli2 = Cli::parse_from(["reader", "-a", "book.txt"]);
        assert_eq!(cli2.file_path(), Some(PathBuf::from("book.txt")));
        assert!(cli2.agent);

        let cli3 = Cli::parse_from(["reader", "--discreet", "book.txt"]);
        assert_eq!(cli3.file_path(), Some(PathBuf::from("book.txt")));
        assert!(cli3.agent);

        let cli4 = Cli::parse_from(["reader", "-a", "--agent-lines", "15", "book.txt"]);
        assert_eq!(cli4.agent_lines, Some(15));

        let cli5 = Cli::parse_from(["reader", "--discreet-lines", "8", "book.txt"]);
        assert_eq!(cli5.agent_lines, Some(8));
    }

    #[test]
    fn parses_unquoted_direct_file_open_with_spaces() {
        let cli = Cli::parse_from([
            "reader",
            "Liberal\\A",
            "Grammar",
            "of",
            "the",
            "English",
            "Language",
            "Barnes",
            "-",
            "William",
            "Cobbett.epub",
        ]);
        assert_eq!(
            cli.file_path(),
            Some(PathBuf::from(
                "Liberal\\A Grammar of the English Language Barnes - William Cobbett.epub"
            ))
        );
        assert!(cli.command.is_none());
    }

    #[test]
    fn parses_bookmark_add() {
        let cli = Cli::parse_from(["reader", "bookmark", "add", "abc123", "good part"]);
        let Some(Command::Bookmark { command }) = cli.command else {
            panic!("expected bookmark command");
        };
        let BookmarkCommand::Add { book, label } = command else {
            panic!("expected bookmark add");
        };
        assert_eq!(book, "abc123");
        assert_eq!(label, "good part");
    }

    #[test]
    fn parses_import_command() {
        let cli = Cli::parse_from(["reader", "import", "book.epub", "--open"]);
        assert!(matches!(
            cli.command,
            Some(Command::Import {
                ref file,
                open: true
            }) if file == &PathBuf::from("book.epub")
        ));
    }

    #[test]
    fn add_is_a_visible_import_alias() {
        let cli = Cli::parse_from(["reader", "add", "book.txt"]);
        assert!(matches!(
            cli.command,
            Some(Command::Import {
                ref file,
                open: false
            }) if file == &PathBuf::from("book.txt")
        ));
    }

    #[test]
    fn parses_search_command() {
        let cli = Cli::parse_from(["reader", "search", "abc123", "needle"]);
        let Some(Command::Search { book, query }) = cli.command else {
            panic!("expected search command");
        };

        assert_eq!(book, "abc123");
        assert_eq!(query, "needle");
    }

    #[test]
    fn parses_csv_export_to_file() {
        let cli = Cli::parse_from([
            "reader",
            "export",
            "abc123",
            "--format",
            "csv",
            "--output",
            "events.csv",
        ]);
        assert!(matches!(
            cli.command,
            Some(Command::Export {
                book: Some(ref book),
                format: ExportFormat::Csv,
                output: Some(ref output),
            }) if book == "abc123" && output == &PathBuf::from("events.csv")
        ));
    }

    #[test]
    fn parses_shelf_command() {
        let cli = Cli::parse_from(["reader", "shelf"]);
        assert!(matches!(
            cli.command,
            Some(Command::Shelf { command: None })
        ));
    }

    #[test]
    fn parses_network_configuration_and_switch_commands() {
        let cli = Cli::parse_from([
            "reader",
            "network",
            "configure",
            "https://books.example",
            "--username",
            "me",
            "--ca-certificate",
            "root.pem",
            "--env-file",
            "connection.env",
        ]);
        assert!(
            matches!(cli.command, Some(Command::Network { command: Some(NetworkCommand::Configure { ref url, ref username, ref ca_certificate, ref env_file }) })
            if url == "https://books.example" && username.as_deref() == Some("me") && ca_certificate.as_deref() == Some(std::path::Path::new("root.pem")) && env_file.as_deref() == Some(std::path::Path::new("connection.env")))
        );
        assert!(matches!(
            Cli::parse_from(["reader", "network", "off"]).command,
            Some(Command::Network {
                command: Some(NetworkCommand::Off)
            })
        ));
        assert!(matches!(
            Cli::parse_from(["reader", "network"]).command,
            Some(Command::Network { command: None })
        ));
    }

    #[test]
    fn parses_top_level_refresh_directory() {
        let cli = Cli::parse_from(["reader", "refresh", ".\\Liberal"]);
        assert!(matches!(
            cli.command,
            Some(Command::Refresh { dir: Some(ref dir) })
                if dir == &PathBuf::from(".\\Liberal")
        ));
        assert!(cli.file.is_empty());
    }

    #[test]
    fn parses_shelf_refresh_command() {
        let cli = Cli::parse_from(["reader", "shelf", "refresh"]);
        assert!(matches!(
            cli.command,
            Some(Command::Shelf {
                command: Some(ShelfCommand::Refresh { dir: None })
            })
        ));
    }

    #[test]
    fn parses_shelf_refresh_directory() {
        let cli = Cli::parse_from(["reader", "shelf", "refresh", "Liberal"]);
        assert!(matches!(
            cli.command,
            Some(Command::Shelf {
                command: Some(ShelfCommand::Refresh {
                    dir: Some(ref dir)
                })
            }) if dir == &PathBuf::from("Liberal")
        ));
    }
}
