use std::ops::RangeInclusive;

use super::{PreparedPrint, PrintError, PrintSettings};

pub(crate) struct Printer {
    pub name: String,
    pub is_default: bool,
}

pub(crate) struct PrintJob {
    pub printer: String,
    pub copies: u16,
    pub pages: RangeInclusive<usize>,
}

pub(crate) fn printers() -> Result<Vec<Printer>, PrintError> {
    backend::printers()
}

pub(crate) fn submit(document: &PreparedPrint, job: &PrintJob) -> Result<(), PrintError> {
    submit_with(document, job, backend::submit)
}

pub(super) fn submit_with(
    document: &PreparedPrint,
    job: &PrintJob,
    send: impl FnOnce(&[u8], &PrintSettings, &PrintJob) -> Result<(), PrintError>,
) -> Result<(), PrintError> {
    if job.copies == 0 || job.printer.trim().is_empty() {
        return Err(PrintError::PrintJob);
    }
    let bytes = document.pages_pdf(job.pages.clone())?;
    send(&bytes, document.settings(), job)
}

#[cfg(unix)]
mod backend {
    use std::{
        io::Write,
        process::{Command, Output, Stdio},
    };

    use super::*;

    pub(super) fn printers() -> Result<Vec<Printer>, PrintError> {
        let list = lpstat("-p")?;
        if !list.status.success() {
            if String::from_utf8_lossy(&list.stderr).contains("No destinations added") {
                return Ok(Vec::new());
            }
            return Err(PrintError::Spooler);
        }
        let default = lpstat("-d").ok();
        let default = default.as_ref().map_or("", |output| {
            str::from_utf8(&output.stdout)
                .ok()
                .and_then(|value| value.trim().strip_prefix("system default destination: "))
                .unwrap_or_default()
        });
        Ok(parse_printers(
            &String::from_utf8_lossy(&list.stdout),
            default,
        ))
    }

    fn lpstat(option: &str) -> Result<Output, PrintError> {
        Command::new("/usr/bin/lpstat")
            .env("LC_ALL", "C")
            .arg(option)
            .output()
            .map_err(|_| PrintError::Spooler)
    }

    fn parse_printers(source: &str, default: &str) -> Vec<Printer> {
        source
            .lines()
            .filter_map(|line| {
                let name = line.strip_prefix("printer ")?.split_whitespace().next()?;
                Some(Printer {
                    name: name.into(),
                    is_default: name.eq_ignore_ascii_case(default),
                })
            })
            .collect()
    }

    pub(super) fn submit(
        bytes: &[u8],
        settings: &PrintSettings,
        job: &PrintJob,
    ) -> Result<(), PrintError> {
        let mut client = Command::new("/usr/bin/lp")
            .args(arguments(settings, job))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| PrintError::Spooler)?;
        let writing = client
            .stdin
            .take()
            .ok_or(PrintError::PrintJob)?
            .write_all(bytes);
        let status = client.wait().map_err(|_| PrintError::PrintJob)?;
        if writing.is_err() || !status.success() {
            return Err(PrintError::PrintJob);
        }
        Ok(())
    }

    fn arguments(settings: &PrintSettings, job: &PrintJob) -> [String; 11] {
        [
            "-d".into(),
            job.printer.clone(),
            "-n".into(),
            job.copies.to_string(),
            "-t".into(),
            "SQLTools".into(),
            "-o".into(),
            format!("media={}", settings.paper.label().to_ascii_lowercase()),
            "-o".into(),
            "print-scaling=none".into(),
            "-".into(),
        ]
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cups_parser_and_arguments_can_be_verified_without_a_printer() {
            let listing = parse_printers(
                "printer office is idle\nprinter proof disabled\nignored\n",
                "Proof",
            );
            assert_eq!(listing.len(), 2);
            assert_eq!(listing[0].name, "office");
            assert!(listing[1].is_default);
            let job = PrintJob {
                printer: "office-safe&literal".into(),
                copies: 2,
                pages: 2..=4,
            };
            assert_eq!(
                arguments(&PrintSettings::default(), &job),
                [
                    "-d",
                    "office-safe&literal",
                    "-n",
                    "2",
                    "-t",
                    "SQLTools",
                    "-o",
                    "media=a4",
                    "-o",
                    "print-scaling=none",
                    "-",
                ]
            );
        }
    }
}

#[cfg(windows)]
mod backend {
    use std::io::Write;

    use winprint::{
        printer::{FilePrinter, PrintOutcome, PrinterDevice, WinPdfPrinter},
        ticket::{
            Copies, FeatureOptionPackWithPredefined, PredefinedMediaName,
            PredefinedPageOrientation, PrintCapabilities, PrintTicketBuilder,
        },
    };

    use super::*;
    use crate::printing::PaperSize;

    pub(super) fn printers() -> Result<Vec<Printer>, PrintError> {
        let default = PrinterDevice::user_default().ok().flatten();
        Ok(PrinterDevice::all()
            .map_err(|_| PrintError::Spooler)?
            .into_iter()
            .map(|printer| Printer {
                name: printer.os_name().to_string_lossy().into_owned(),
                is_default: default
                    .as_ref()
                    .is_some_and(|device| device.os_name() == printer.os_name()),
            })
            .collect())
    }

    pub(super) fn submit(
        bytes: &[u8],
        settings: &PrintSettings,
        job: &PrintJob,
    ) -> Result<(), PrintError> {
        let device = PrinterDevice::by_os_name(&job.printer).map_err(|_| PrintError::Spooler)?;
        let mut builder = PrintTicketBuilder::new(&device).map_err(|_| PrintError::PrintJob)?;
        let capabilities = PrintCapabilities::fetch(&device).map_err(|_| PrintError::PrintJob)?;
        let paper = match settings.paper {
            PaperSize::A4 => PredefinedMediaName::ISOA4,
            PaperSize::Letter => PredefinedMediaName::NorthAmericaLetter,
            PaperSize::Legal => PredefinedMediaName::NorthAmericaLegal,
        };
        let media = capabilities
            .page_media_sizes()
            .find(|media| media.as_predefined_name() == Some(paper))
            .ok_or(PrintError::PrinterPaper)?;
        builder.merge(media).map_err(|_| PrintError::PrintJob)?;
        let orientation = if settings.landscape {
            PredefinedPageOrientation::Landscape
        } else {
            PredefinedPageOrientation::Portrait
        };
        if let Some(mode) = capabilities
            .page_orientations()
            .find(|mode| mode.as_predefined_name() == Some(orientation))
        {
            builder.merge(mode).map_err(|_| PrintError::PrintJob)?;
        } else if settings.landscape {
            return Err(PrintError::PrinterPaper);
        }
        builder
            .merge(Copies(job.copies))
            .map_err(|_| PrintError::PrintJob)?;
        let ticket = builder.build().map_err(|_| PrintError::PrintJob)?;
        let mut file = tempfile::Builder::new()
            .prefix("SQLTools-")
            .suffix(".pdf")
            .tempfile()?;
        file.write_all(bytes)?;
        file.flush()?;
        match WinPdfPrinter::new(device)
            .print(file.path(), ticket)
            .map_err(|_| PrintError::PrintJob)?
        {
            PrintOutcome::Completed => Ok(()),
            PrintOutcome::Canceled => Err(PrintError::Canceled),
        }
    }
}
