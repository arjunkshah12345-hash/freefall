//! Read-only: print one snapshot and how long it took. Does not move the pointer or open apps.

fn main() -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    let desktop = freefall_desktop::native()?;
    let permissions = desktop.permissions();
    let snapshot = desktop.snapshot(true)?;
    let elapsed = started.elapsed();
    println!("snapshot {} ms", elapsed.as_millis());
    println!("app: {}", snapshot.app);
    println!("window: {}", snapshot.window);
    println!(
        "screen: {:.0},{:.0} {:.0}x{:.0}",
        snapshot.screen.x, snapshot.screen.y, snapshot.screen.w, snapshot.screen.h
    );
    match &snapshot.image {
        Some(image) => println!(
            "image: {}x{} jpeg {} bytes",
            image.width,
            image.height,
            image.jpeg.len()
        ),
        None => println!("image: none"),
    }
    println!("elements: {}", snapshot.elements.len());
    for element in snapshot.elements.iter().take(40) {
        println!(
            "  {:>3} {:<12} {:<28} {:.0},{:.0} {:.0}x{:.0}{}",
            element.id,
            element.role,
            element.name.chars().take(28).collect::<String>(),
            element.rect.x,
            element.rect.y,
            element.rect.w,
            element.rect.h,
            if element.focused { " focused" } else { "" }
        );
    }
    println!(
        "permissions: accessibility={} screen={}",
        permissions.accessibility, permissions.screen
    );
    for note in &permissions.notes {
        println!("note: {note}");
    }
    Ok(())
}
