// Only this small runtime is used by the copy of the launcher in StarCraft.
// It avoids the launcher's CRT, thread-local state, and std I/O initialization.
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::ptr::null_mut;
use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapAlloc, HeapFree};
use windows_sys::Win32::System::Threading::{
    AcquireSRWLockExclusive, ReleaseSRWLockExclusive, SRWLOCK,
};

struct ProcessHeap;

#[global_allocator]
static ALLOCATOR: ProcessHeap = ProcessHeap;

unsafe impl GlobalAlloc for ProcessHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let alignment = layout.align().max(core::mem::align_of::<*mut u8>());
        let header = core::mem::size_of::<*mut u8>();
        let Some(size) = layout.size().checked_add(alignment - 1 + header) else {
            return null_mut();
        };
        let allocation = HeapAlloc(GetProcessHeap(), 0, size).cast::<u8>();
        if allocation.is_null() {
            return null_mut();
        }
        let padding = allocation.add(header).align_offset(alignment);
        let data = allocation.add(header + padding);
        data.sub(header).cast::<*mut u8>().write(allocation);
        data
    }

    unsafe fn dealloc(&self, data: *mut u8, _: Layout) {
        let header = core::mem::size_of::<*mut u8>();
        let allocation = data.sub(header).cast::<*mut u8>().read();
        HeapFree(GetProcessHeap(), 0, allocation.cast());
    }
}

pub struct Lock<T> {
    lock: UnsafeCell<SRWLOCK>,
    value: UnsafeCell<T>,
}
unsafe impl<T: Send> Sync for Lock<T> {}

impl<T> Lock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            lock: UnsafeCell::new(SRWLOCK { Ptr: null_mut() }),
            value: UnsafeCell::new(value),
        }
    }

    pub fn with<U>(&self, action: impl FnOnce(&mut T) -> U) -> U {
        struct Guard(*mut SRWLOCK);
        impl Drop for Guard {
            fn drop(&mut self) {
                unsafe { ReleaseSRWLockExclusive(self.0) }
            }
        }

        unsafe {
            AcquireSRWLockExclusive(self.lock.get());
            let _guard = Guard(self.lock.get());
            action(&mut *self.value.get())
        }
    }
}

static OUTPUT: Lock<()> = Lock::new(());

pub fn log(stderr: bool, args: fmt::Arguments<'_>) {
    struct Output(windows_sys::Win32::Foundation::HANDLE);
    impl Write for Output {
        fn write_str(&mut self, buffer: &str) -> fmt::Result {
            let mut bytes = buffer.as_bytes();
            while !bytes.is_empty() {
                let mut written = 0;
                if unsafe {
                    WriteFile(
                        self.0,
                        bytes.as_ptr().cast(),
                        bytes.len() as u32,
                        &mut written,
                        null_mut(),
                    )
                } == 0
                    || written == 0
                {
                    return Err(fmt::Error);
                }
                bytes = &bytes[written as usize..];
            }
            Ok(())
        }
    }

    let handle = unsafe {
        GetStdHandle(if stderr {
            STD_ERROR_HANDLE
        } else {
            STD_OUTPUT_HANDLE
        })
    };
    if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
        OUTPUT.with(|_| {
            let _ = Output(handle).write_fmt(args);
        });
    }
}

pub fn error(operation: &str) -> alloc::string::String {
    let code = unsafe { GetLastError() };
    alloc::format!("{operation} (Win32 error {code})")
}
