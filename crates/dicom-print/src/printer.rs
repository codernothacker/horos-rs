//! What a user says about a printer.

use crate::status::Error;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;
use viewer_net::{ClientConfig, DicomClient, RemoteNode, Timeouts, TlsClient, is_ae_title};

/// Certificate files are PEM. Only their paths are kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tls {
    /// Trusted certificates. `None` trusts those of the operating system.
    pub roots: Option<PathBuf>,
    pub identity: Option<Identity>,
    /// Name in the certificate, when it is not the host.
    pub server_name: Option<String>,
}

/// Shown to a printer that asks who is there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

/// Names of the enumerated values in DICOM and for the user.
macro_rules! terms {
    ($(#[$doc:meta])* $name:ident { $($(#[$one:meta])* $value:ident, $dicom:literal, $text:literal;)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$one])* $value,)* }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$value,)*];

            /// As DICOM writes it.
            pub fn term(self) -> &'static str {
                match self { $(Self::$value => $dicom,)* }
            }

            pub fn text(self) -> &'static str {
                match self { $(Self::$value => $text,)* }
            }
        }
    };
}

terms! {
    Medium {
        #[default]
        BlueFilm, "BLUE FILM", "Blue film";
        ClearFilm, "CLEAR FILM", "Clear film";
        MammoBlueFilm, "MAMMO BLUE FILM", "Blue film for mammography";
        MammoClearFilm, "MAMMO CLEAR FILM", "Clear film for mammography";
        Paper, "PAPER", "Paper";
    }
}

terms! {
    Destination {
        Magazine, "MAGAZINE", "Magazine";
        #[default]
        Processor, "PROCESSOR", "Processor";
    }
}

terms! {
    Priority {
        High, "HIGH", "High";
        #[default]
        Medium, "MED", "Medium";
        Low, "LOW", "Low";
    }
}

terms! {
    /// How the printer makes a page larger that has fewer dots than the film.
    Magnification {
        None, "NONE", "None";
        Bilinear, "BILINEAR", "Bilinear";
        #[default]
        Cubic, "CUBIC", "Cubic";
        Replicate, "REPLICATE", "Replicate";
    }
}

terms! {
    FilmSize {
        In8x10, "8INX10IN", "8 x 10 in";
        In8_5x11, "8_5INX11IN", "8.5 x 11 in";
        In10x12, "10INX12IN", "10 x 12 in";
        In10x14, "10INX14IN", "10 x 14 in";
        In11x14, "11INX14IN", "11 x 14 in";
        In11x17, "11INX17IN", "11 x 17 in";
        In14x14, "14INX14IN", "14 x 14 in";
        #[default]
        In14x17, "14INX17IN", "14 x 17 in";
        Cm24x24, "24CMX24CM", "24 x 24 cm";
        Cm24x30, "24CMX30CM", "24 x 30 cm";
        A4, "A4", "A4";
        A3, "A3", "A3";
    }
}

terms! {
    Color {
        #[default]
        Grey, "MONOCHROME2", "Grey";
        Rgb, "RGB", "Colour";
    }
}

impl FilmSize {
    /// Width and height of an upright film, mm.
    pub fn size(self) -> [f64; 2] {
        let inches = |w: f64, h: f64| [w * 25.4, h * 25.4];
        match self {
            Self::In8x10 => inches(8.0, 10.0),
            Self::In8_5x11 => inches(8.5, 11.0),
            Self::In10x12 => inches(10.0, 12.0),
            Self::In10x14 => inches(10.0, 14.0),
            Self::In11x14 => inches(11.0, 14.0),
            Self::In11x17 => inches(11.0, 17.0),
            Self::In14x14 => inches(14.0, 14.0),
            Self::In14x17 => inches(14.0, 17.0),
            Self::Cm24x24 => [240.0, 240.0],
            Self::Cm24x30 => [240.0, 300.0],
            Self::A4 => [210.0, 297.0],
            Self::A3 => [297.0, 420.0],
        }
    }
}

impl Medium {
    pub fn is_paper(self) -> bool {
        self == Self::Paper
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Printer {
    /// For the user, and unique.
    pub name: String,
    pub host: String,
    pub port: u16,
    pub ae_title: String,
    /// Ours. Many printers only take jobs of those they know.
    pub our_ae_title: String,
    pub tls: Option<Tls>,
    pub color: Color,
    pub film: FilmSize,
    pub medium: Medium,
    pub destination: Destination,
    pub priority: Priority,
    pub copies: u8,
    /// Dots per inch that it prints.
    pub dpi: f64,
    /// What it cannot reach at each edge of the film, mm.
    pub edge: f64,
    pub magnification: Magnification,
    /// In hundredths of the optical density. `None` leaves it to the printer.
    pub max_density: Option<u16>,
    /// For what only this kind of printer knows.
    pub configuration: String,
}

impl Default for Printer {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: 104,
            ae_title: String::new(),
            our_ae_title: "VIEWER".into(),
            tls: None,
            color: Color::default(),
            film: FilmSize::default(),
            medium: Medium::default(),
            destination: Destination::default(),
            priority: Priority::default(),
            copies: 1,
            dpi: 300.0,
            edge: 5.0,
            magnification: Magnification::default(),
            max_density: None,
            configuration: String::new(),
        }
    }
}

impl Printer {
    pub const MOST_COPIES: u8 = 20;
    pub const DPI: [f64; 2] = [50.0, 1200.0];
    pub const EDGE: [f64; 2] = [0.0, 50.0];
    /// Of a page, in dots. More would be 200 MB in colour.
    const MOST_DOTS: f64 = 70e6;

    /// What is wrong with it, for the user.
    pub fn check(&self) -> Result<(), &'static str> {
        let within = |v: f64, [low, high]: [f64; 2]| (low..=high).contains(&v);
        let [width, height] = self.film.size().map(|mm| mm / 25.4 * self.dpi);
        match () {
            _ if self.name.trim().is_empty() => Err("Give the printer a name."),
            _ if self.host.trim().is_empty()
                || self.host.contains(|c: char| c.is_whitespace() || c == '/') =>
            {
                Err("Enter the host name or the IP address of the printer.")
            }
            _ if self.port == 0 => Err("Enter the port of the printer."),
            _ if !is_ae_title(&self.ae_title) => {
                Err("The AE title of the printer is 1 to 16 plain letters, digits and signs.")
            }
            _ if !is_ae_title(&self.our_ae_title) => {
                Err("Our AE title is 1 to 16 plain letters, digits and signs.")
            }
            _ if !(1..=Self::MOST_COPIES).contains(&self.copies) => {
                Err("The number of copies is from 1 to 20.")
            }
            _ if !within(self.dpi, Self::DPI) => Err("The dots per inch are from 50 to 1200."),
            _ if !within(self.edge, Self::EDGE) => Err("The edge is from 0 to 50 mm."),
            _ if width * height > Self::MOST_DOTS => {
                Err("These are too many dots for one page. Choose fewer dots per inch.")
            }
            _ if self.max_density.is_some_and(|d| !(1..=500).contains(&d)) => {
                Err("The greatest density is from 1 to 500, in hundredths.")
            }
            _ if self.configuration.chars().count() > 1024
                || self.configuration.contains(char::is_control) =>
            {
                Err("The configuration has at most 1024 letters, all on one line.")
            }
            _ => Ok(()),
        }
    }

    /// Reads the certificate files.
    pub(crate) fn client(&self) -> Result<DicomClient, Error> {
        self.check().map_err(Error::Settings)?;
        let host = self.host.trim();
        let mut remote = RemoteNode::new(host, self.port, self.ae_title.trim());
        if let Some(tls) = &self.tls {
            remote = remote.with_tls(tls.client()?);
        }
        let mut config = ClientConfig::new(self.our_ae_title.trim());
        config.timeouts = Timeouts {
            // A printer may first have to finish the film that it is at.
            response: Duration::from_secs(120),
            ..Timeouts::default()
        };
        Ok(DicomClient::new(config, remote))
    }
}

impl Tls {
    fn client(&self) -> Result<TlsClient, Error> {
        let read = |path: &Path| std::fs::read(path).map_err(|_| Error::Certificates);
        let unusable = |_| Error::Certificates;
        let client = match &self.roots {
            Some(path) => TlsClient::from_pem_roots(&read(path)?),
            None => TlsClient::from_system_roots(),
        };
        let mut client = client.map_err(unusable)?;
        if let Some(id) = &self.identity {
            let (certificate, key) = (read(&id.certificate)?, read(&id.key)?);
            client = client.with_identity(&certificate, &key).map_err(unusable)?;
        }
        Ok(match &self.server_name {
            Some(name) => client.with_server_name(name),
            None => client,
        })
    }
}

/// What a printer says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    /// `NORMAL`, `WARNING` or `FAILURE`, and why. Empty when it does not say.
    pub status: String,
    pub info: String,
    pub model: String,
    pub grey: bool,
    pub color: bool,
    /// It can be told what the grey values mean.
    pub lut: bool,
}
