import Testing
@testable import KeltaKit

/// Spec p8/02 R37: the class comes from the column's width, the same on iPhone, iPad and Mac.
struct LayoutTests {
    @Test(arguments: [(0.0, ContainerSizeClass.compact), (320, .compact), (599, .compact), (599.9, .compact), (600, .medium), (839, .medium), (840, .expanded), (1366, .expanded)])
    func widthDecidesTheClass(width: Double, expected: ContainerSizeClass) {
        #expect(ContainerSizeClass(width: width) == expected)
    }

    @Test func classesAreOrdered() {
        #expect(ContainerSizeClass.compact < .medium)
        #expect(ContainerSizeClass.medium < .expanded)
    }
}
