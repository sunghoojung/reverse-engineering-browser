//! A long run of plain numbers, written from front to back and then read at any
//! place.
//!
//! The states of a long run take more room than a laptop's memory, and one read
//! of them touches a few pages. So a column past a few megabytes is kept in a
//! file that has no name, mapped into memory: the system takes its pages out when
//! it needs the room, and the file is gone with the process. The file is this
//! process's alone, so nobody can cut it short under the mapping.
use std::{
    fs::File,
    io::{self, Write},
    ops::{Deref, DerefMut},
    os::fd::AsRawFd,
    ptr::NonNull,
};

/// Bytes a column holds before it goes to a file.
const HERE_BYTES: usize = 8 << 20;

/// A number that is all of its bytes, any of which may have any value.
///
/// # Safety
/// The type has no padding and no invalid bit pattern.
pub unsafe trait Plain: Copy + Default + Send + Sync + 'static {}
unsafe impl Plain for u8 {}
unsafe impl Plain for u32 {}
unsafe impl Plain for u64 {}
unsafe impl Plain for i64 {}
unsafe impl Plain for super::value::Value {}

fn as_bytes<T: Plain>(items: &[T]) -> &[u8] {
    // SAFETY: a `Plain` number is all of its bytes.
    unsafe { std::slice::from_raw_parts(items.as_ptr().cast(), std::mem::size_of_val(items)) }
}

struct Mapped<T> {
    at: NonNull<T>,
    len: usize,
}
// SAFETY: the mapping is owned by the column, and shared only as `&[T]`.
unsafe impl<T: Plain> Send for Mapped<T> {}
unsafe impl<T: Plain> Sync for Mapped<T> {}

impl<T> Drop for Mapped<T> {
    fn drop(&mut self) {
        // SAFETY: the range `map` returned, unmapped once.
        unsafe { libc::munmap(self.at.as_ptr().cast(), self.len * size_of::<T>()) };
    }
}

enum Store<T> {
    Here(Vec<T>),
    File(Mapped<T>),
}

pub struct Column<T>(Store<T>);

impl<T: Plain> Column<T> {
    /// `len` zeros to be filled in any order.
    pub fn zeroed(len: usize) -> io::Result<Self> {
        if len * size_of::<T>() <= HERE_BYTES {
            return Ok(Self(Store::Here(vec![T::default(); len])));
        }
        // Written and not left as a hole: a full disk is an error here, and would
        // end the process at a write through the mapping.
        let mut file = tempfile::tempfile()?;
        let zeros = vec![0u8; HERE_BYTES];
        let mut left = len * size_of::<T>();
        while left > 0 {
            let n = left.min(zeros.len());
            file.write_all(&zeros[..n])?;
            left -= n;
        }
        Self::map(&file, len)
    }

    fn map(file: &File, len: usize) -> io::Result<Self> {
        // SAFETY: `len` items were written to a file nobody else can name.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len * size_of::<T>(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let at = NonNull::new(at.cast()).ok_or_else(|| io::Error::other("no mapping"))?;
        Ok(Self(Store::File(Mapped { at, len })))
    }
}

impl<T> Deref for Column<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match &self.0 {
            Store::Here(items) => items,
            // SAFETY: the mapping holds `len` items for as long as it lives.
            Store::File(m) => unsafe { std::slice::from_raw_parts(m.at.as_ptr(), m.len) },
        }
    }
}

impl<T> DerefMut for Column<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        match &mut self.0 {
            Store::Here(items) => items,
            // SAFETY: as above, and `&mut self` is the only way to it.
            Store::File(m) => unsafe { std::slice::from_raw_parts_mut(m.at.as_ptr(), m.len) },
        }
    }
}

/// A column while it is written.
pub struct Writer<T> {
    buffer: Vec<T>,
    file: Option<File>,
    len: usize,
}

impl<T> Default for Writer<T> {
    fn default() -> Self {
        Self {
            buffer: Vec::new(),
            file: None,
            len: 0,
        }
    }
}

impl<T: Plain> Writer<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn push(&mut self, item: T) -> io::Result<()> {
        if self.buffer.len() * size_of::<T>() >= HERE_BYTES {
            self.spill()?;
        }
        self.buffer.push(item);
        self.len += 1;
        Ok(())
    }

    pub fn extend(&mut self, items: &[T]) -> io::Result<()> {
        for part in items.chunks((HERE_BYTES / size_of::<T>()).max(1)) {
            if (self.buffer.len() + part.len()) * size_of::<T>() > HERE_BYTES {
                self.spill()?;
            }
            self.buffer.extend_from_slice(part);
            self.len += part.len();
        }
        Ok(())
    }

    fn spill(&mut self) -> io::Result<()> {
        let file = match &mut self.file {
            Some(file) => file,
            none => none.insert(tempfile::tempfile()?),
        };
        file.write_all(as_bytes(&self.buffer))?;
        self.buffer.clear();
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<Column<T>> {
        if self.file.is_none() {
            self.buffer.shrink_to_fit();
            return Ok(Column(Store::Here(self.buffer)));
        }
        self.spill()?;
        let file = self.file.take().expect("just written");
        Column::map(&file, self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_reads_the_same_from_memory_and_from_a_file() {
        for len in [0usize, 1, 1000, HERE_BYTES / 8, HERE_BYTES / 8 * 2 + 77] {
            let mut writer = Writer::<u64>::default();
            for at in 0..len / 2 {
                writer.push(at as u64 * 3).unwrap();
            }
            let rest: Vec<u64> = (len / 2..len).map(|at| at as u64 * 3).collect();
            writer.extend(&rest).unwrap();
            assert_eq!(writer.len(), len);
            let column = writer.finish().unwrap();
            assert_eq!(column.len(), len);
            assert!(column.iter().enumerate().all(|(at, v)| *v == at as u64 * 3));
        }
    }

    #[test]
    fn zeros_can_be_filled_in_any_order() {
        let len = HERE_BYTES / 4 + 5;
        let mut column = Column::<u32>::zeroed(len).unwrap();
        assert!(column.iter().all(|v| *v == 0));
        for at in (0..len).rev() {
            column[at] = at as u32;
        }
        assert!(column.iter().enumerate().all(|(at, v)| *v == at as u32));
    }
}
