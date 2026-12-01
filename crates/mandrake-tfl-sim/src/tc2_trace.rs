#[cfg(test)]
thread_local! {
    static LOG: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[inline]
pub(crate) fn log(line: impl FnOnce() -> String) {
    #[cfg(test)]
    LOG.with(|l| l.borrow_mut().push(line()));
    #[cfg(not(test))]
    let _ = line;
}
