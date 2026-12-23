class Model:
    def save(self):
        return self.validate()

    def validate(self):
        return True

    @property
    def label(self) -> str:
        return "model"
