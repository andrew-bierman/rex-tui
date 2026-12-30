QT += core gui qml quick quickcontrols2
CONFIG += c++17 warn_on
TARGET = rex-qt
TEMPLATE = app
SOURCES += main.cpp frontend.cpp terminal.cpp actions.cpp settings.cpp platform.cpp terminal_shapes.cpp
HEADERS += frontend.h terminal.h actions.h settings.h platform.h terminal_shapes.h
RESOURCES += resources.qrc
contains(CONFIG, test_driver) {
    QT += testlib
    DEFINES += REX_QT_TEST_DRIVER
    TARGET = rex-qt-test-driver
    SOURCES += test_driver.cpp
    HEADERS += test_driver.h
}
