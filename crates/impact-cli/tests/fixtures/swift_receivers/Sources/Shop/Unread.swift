extension Runner {
    static let scanning = Runner(title: "scan") { counter in
        let row = counter.first()
        counter.scan()
        if row {
