//! The connection to crown-contextd. It connects on the first report, and again when contextd
//! restarted or dropped the connection.

use std::time::Duration;

use context_protocol::BrowserReport;
use context_protocol::context::Client;
use crownos_ipc::Error;

const REPLY_TIMEOUT: Option<Duration> = Some(Duration::from_secs(2));

#[derive(Default)]
pub(crate) struct Contextd {
    client: Option<Client>,
}

impl Contextd {
    /// Sends `report`. A refusal by contextd comes back as is; a broken connection is made
    /// again once.
    pub(crate) fn send(&mut self, report: &BrowserReport) -> Result<(), Error> {
        match self.try_send(report) {
            Err(Error::Remote(refusal)) => Err(Error::Remote(refusal)),
            Err(_) => {
                self.client = None;
                self.try_send(report)
            }
            Ok(()) => Ok(()),
        }
    }

    fn try_send(&mut self, report: &BrowserReport) -> Result<(), Error> {
        let client = match &mut self.client {
            Some(client) => client,
            None => self.client.insert(Client::connect()?),
        };
        let pending = client.report_browser(report.clone())?;
        client.wait(pending, REPLY_TIMEOUT)
    }
}
