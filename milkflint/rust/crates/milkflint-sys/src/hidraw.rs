//! USB HID devices through the kernel's hidraw.
//!
//! What each one says of itself is read from sysfs (`/sys/class/hidraw`),
//! without opening it, so looking for one never disturbs a keyboard or
//! another program's device. An opened one ([`Hidraw`]) gives the reports it
//! sends by itself and answers for one asked by its number. Nothing here
//! sends a report to a device.

use std::io;

use crate::Root;

/// Where the kernel lists them.
pub const CLASS: &str = "/sys/class/hidraw";
/// The longest report descriptor the kernel takes
/// (`HID_MAX_DESCRIPTOR_SIZE`).
pub const MAX_DESCRIPTOR: usize = 4096;
/// The longest report asked for or read, its number included.
pub const MAX_REPORT: usize = 256;

/// A HID device, as sysfs describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Device {
    /// `hidraw0`
    pub node: String,
    /// Its maker's number (USB's idVendor).
    pub vendor: u16,
    /// Its product number (USB's idProduct).
    pub product: u16,
    /// Its maker and product, as it calls itself.
    pub name: String,
    /// Its serial number, empty when it gives none.
    pub serial: String,
    /// Its report descriptor.
    pub descriptor: Vec<u8>,
}

/// `HID_ID=0003:0000051D:00000002`: the bus, the vendor and the product.
fn ids(id: &str) -> Option<(u16, u16)> {
    let mut parts = id.split(':').skip(1);
    let mut next = || u16::try_from(u32::from_str_radix(parts.next()?, 16).ok()?).ok();
    Some((next()?, next()?))
}

/// The HID devices there are, by node.
pub fn devices(root: &Root) -> Vec<Device> {
    root.list(CLASS)
        .into_iter()
        .filter_map(|node| {
            let dir = format!("{CLASS}/{node}/device");
            let mut descriptor = root.read_bytes(format!("{dir}/report_descriptor")).ok()??;
            descriptor.truncate(MAX_DESCRIPTOR);
            let uevent = root.read_or_empty(format!("{dir}/uevent"));
            let value = |key: &str| {
                uevent
                    .lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                    .unwrap_or_default()
                    .trim()
            };
            let (vendor, product) = ids(value("HID_ID")).unwrap_or_default();
            Some(Device {
                vendor,
                product,
                name: value("HID_NAME").to_owned(),
                serial: value("HID_UNIQ").to_owned(),
                descriptor,
                node,
            })
        })
        .collect()
}

/// Which kind of report is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// One the device also sends by itself.
    Input,
    /// One it gives only when asked.
    Feature,
}

/// An opened HID device's reports: [`Hidraw`], or a test's own.
pub trait Reports: Send {
    /// Report `id` (0 when the device doesn't number them), its number
    /// first, at most `len` bytes after it. A device may give fewer.
    ///
    /// # Errors
    /// The device doesn't answer for it, or has gone.
    fn ask(&mut self, kind: Kind, id: u8, len: usize) -> io::Result<Vec<u8>>;

    /// The next report the device sends by itself, as the kernel gives it
    /// (without a number when the device doesn't number them). Dropping the
    /// wait loses nothing.
    ///
    /// # Errors
    /// The device has gone.
    fn sent(&mut self) -> impl Future<Output = io::Result<Vec<u8>>> + Send;
}

pub use imp::Hidraw;

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::c_void;
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read as _};
    use std::os::unix::fs::OpenOptionsExt as _;

    use rustix::ioctl::{Direction, Ioctl, IoctlOutput, Opcode, ioctl, opcode};
    use tokio::io::Interest;
    use tokio::io::unix::AsyncFd;

    use super::{Kind, MAX_REPORT, Reports};
    use crate::Root;

    /// A HID device, opened.
    #[derive(Debug)]
    pub struct Hidraw(AsyncFd<File>);

    impl Hidraw {
        /// Opens `/dev/<node>`. Other programs may have it open too.
        ///
        /// # Errors
        /// It isn't there, or this isn't root.
        #[allow(
            unsafe_code,
            reason = "tokio's registration of a descriptor is unsafe since 1.54 (its I/O safety)"
        )]
        pub fn open(root: &Root, node: &str) -> io::Result<Self> {
            let flags = i32::try_from(rustix::fs::OFlags::NONBLOCK.bits())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(flags)
                .open(root.path(format!("/dev/{node}")))?;
            // SAFETY: the registration owns the file moved into it, so its
            // descriptor stays open, and is no other resource, for as long
            // as it is registered.
            let fd = unsafe { AsyncFd::register_with_interest(file, Interest::READABLE) }?;
            Ok(Self(fd))
        }
    }

    /// `HIDIOCGFEATURE(len)` and `HIDIOCGINPUT(len)`: the report's number
    /// goes in the first byte, the report comes back over it.
    struct Ask<'a> {
        number: u8,
        buf: &'a mut [u8],
    }

    // SAFETY: the kernel writes at most the length in the opcode, which is
    // the borrowed buffer's own (`_IOC(READ|WRITE, 'H', number, len)`), and
    // the call's result is how many bytes it wrote.
    #[allow(unsafe_code, reason = "rustix has no wrapper for hidraw's ioctls")]
    unsafe impl Ioctl for Ask<'_> {
        type Output = usize;

        const IS_MUTATING: bool = true;

        fn opcode(&self) -> Opcode {
            opcode::from_components(Direction::ReadWrite, b'H', self.number, self.buf.len())
        }

        fn as_ptr(&mut self) -> *mut c_void {
            self.buf.as_mut_ptr().cast()
        }

        unsafe fn output_from_ptr(out: IoctlOutput, _: *mut c_void) -> rustix::io::Result<usize> {
            usize::try_from(out).map_err(|_| rustix::io::Errno::IO)
        }
    }

    impl Reports for Hidraw {
        fn ask(&mut self, kind: Kind, id: u8, len: usize) -> io::Result<Vec<u8>> {
            let number = match kind {
                Kind::Feature => 0x07,
                Kind::Input => 0x0a,
            };
            let mut buf = vec![0; len.saturating_add(1).min(MAX_REPORT)];
            if let Some(first) = buf.first_mut() {
                *first = id;
            }
            let ask = Ask {
                number,
                buf: &mut buf,
            };
            // SAFETY: `Ask` describes exactly these two ioctls (see its
            // implementation), and the descriptor is a hidraw device's.
            #[allow(unsafe_code, reason = "rustix has no wrapper for hidraw's ioctls")]
            let n = unsafe { ioctl(self.0.get_ref(), ask) }?;
            buf.truncate(n);
            Ok(buf)
        }

        async fn sent(&mut self) -> io::Result<Vec<u8>> {
            loop {
                let mut ready = self.0.readable().await?;
                let mut buf = vec![0; MAX_REPORT];
                match ready.try_io(|fd| fd.get_ref().read(&mut buf)) {
                    Ok(Ok(0)) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(Ok(n)) => {
                        buf.truncate(n);
                        return Ok(buf);
                    }
                    Ok(Err(e)) => return Err(e),
                    // not readable after all: wait again
                    Err(_) => {}
                }
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::io;

    use super::{Kind, Reports};
    use crate::Root;

    /// A HID device, opened (Linux only).
    #[derive(Debug)]
    pub struct Hidraw(());

    impl Hidraw {
        /// Fails: hidraw is Linux's.
        ///
        /// # Errors
        /// Always.
        pub fn open(_: &Root, _: &str) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    impl Reports for Hidraw {
        fn ask(&mut self, _: Kind, _: u8, _: usize) -> io::Result<Vec<u8>> {
            Err(io::ErrorKind::Unsupported.into())
        }

        fn sent(&mut self) -> impl Future<Output = io::Result<Vec<u8>>> + Send {
            std::future::ready(Err(io::ErrorKind::Unsupported.into()))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests")]
mod tests {
    use super::*;

    fn write(root: &Root, path: &str, bytes: &[u8]) {
        let p = root.path(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    #[test]
    fn devices_from_sysfs() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert_eq!(devices(&root), [], "no HID device: no folder at all");
        write(
            &root,
            "/sys/class/hidraw/hidraw0/device/report_descriptor",
            &[0x05, 0x84],
        );
        write(
            &root,
            "/sys/class/hidraw/hidraw0/device/uevent",
            b"DRIVER=hid-generic\nHID_ID=0003:0000051D:00000002\n\
              HID_NAME=American Power Conversion Back-UPS ES 700G \nHID_UNIQ=5B0000T00000\n",
        );
        // one with no serial number and an id that isn't one
        write(
            &root,
            "/sys/class/hidraw/hidraw1/device/report_descriptor",
            &[0x05, 0x01],
        );
        write(
            &root,
            "/sys/class/hidraw/hidraw1/device/uevent",
            b"HID_ID=odd\nHID_NAMES=x\n",
        );
        // one that went while it was read
        std::fs::create_dir_all(root.path("/sys/class/hidraw/hidraw2")).unwrap();
        assert_eq!(
            devices(&root),
            [
                Device {
                    node: "hidraw0".into(),
                    vendor: 0x051d,
                    product: 2,
                    name: "American Power Conversion Back-UPS ES 700G".into(),
                    serial: "5B0000T00000".into(),
                    descriptor: vec![0x05, 0x84],
                },
                Device {
                    node: "hidraw1".into(),
                    descriptor: vec![0x05, 0x01],
                    ..Device::default()
                },
            ]
        );
    }

    #[test]
    fn a_descriptor_no_longer_than_the_kernel_takes() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        write(
            &root,
            "/sys/class/hidraw/hidraw0/device/report_descriptor",
            &[0; MAX_DESCRIPTOR + 1],
        );
        assert!(
            devices(&root)
                .iter()
                .all(|d| d.descriptor.len() == MAX_DESCRIPTOR)
        );
    }

    #[test]
    fn vendor_and_product() {
        assert_eq!(ids("0003:00000764:00000501"), Some((0x0764, 0x0501)));
        assert_eq!(ids("0003:00000001:00000000"), Some((1, 0)));
        for bad in ["", "0003", "0003:0000051D", "0003:1FFFF:1", "x:y:z"] {
            assert_eq!(ids(bad), None, "{bad:?}");
        }
    }

    /// A pipe stands in for the device: opened both ways, it waits as one
    /// does, and has no reports to ask for.
    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn what_a_device_sends() {
        use rustix::fs::{CWD, FileType, Mode, mknodat};

        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        assert!(Hidraw::open(&root, "hidraw0").is_err());
        let node = root.path("/dev/hidraw0");
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        mknodat(CWD, &node, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        let mut device = Hidraw::open(&root, "hidraw0").unwrap();
        std::fs::write(&node, [7, 1, 2]).unwrap();
        assert_eq!(device.sent().await.unwrap(), [7, 1, 2]);
        let more = tokio::time::timeout(std::time::Duration::from_millis(20), device.sent());
        assert!(more.await.is_err());
        for kind in [Kind::Feature, Kind::Input] {
            let refused = device.ask(kind, 7, 8).unwrap_err();
            assert_eq!(refused.raw_os_error(), Some(25), "ENOTTY");
        }
    }
}
