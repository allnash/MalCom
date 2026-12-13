"""Run from Thonny with the MicroPython (ESP32) interpreter. Stop with Ctrl+C."""

import bluetooth
import time
from micropython import const


DEVICE_NAME = "Thonny-HELLO"
SERVICE_UUID = bluetooth.UUID("2d67b831-95c5-4bea-892d-1f5b71c16119")
HELLO_UUID = bluetooth.UUID("2d67b832-95c5-4bea-892d-1f5b71c16119")
_IRQ_CENTRAL_DISCONNECT = const(2)
_IRQ_GATTS_WRITE = const(3)


def receive_hello():
    ble = bluetooth.BLE()
    ble.active(True)
    try:
        ble.config(gap_name=DEVICE_NAME)
        service = (SERVICE_UUID, ((HELLO_UUID, bluetooth.FLAG_WRITE),))
        ((hello_handle,),) = ble.gatts_register_services((service,))

        # Advertise the complete 128-bit service UUID; put the name in the scan
        # response so both fit within the 31-byte legacy advertising limit.
        advertisement = b"\x02\x01\x06\x11\x07" + bytes(SERVICE_UUID)
        name = DEVICE_NAME.encode()
        scan_response = bytes((len(name) + 1, 0x09)) + name
        received_count = 0

        def advertise():
            ble.gap_advertise(100_000, adv_data=advertisement, resp_data=scan_response)

        def on_event(event, data):
            nonlocal received_count
            if event == _IRQ_GATTS_WRITE and data[1] == hello_handle:
                if ble.gatts_read(hello_handle) == b"HELLO":
                    received_count += 1
            elif event == _IRQ_CENTRAL_DISCONNECT:
                advertise()

        ble.irq(on_event)
        advertise()
        print("Ready. Select Thonny-HELLO in the app. Press Ctrl+C to stop.")
        printed_count = 0
        while True:
            while printed_count < received_count:
                print("HELLO")
                printed_count += 1
            time.sleep_ms(25)
    finally:
        ble.irq(None)
        ble.active(False)


if __name__ == "__main__":
    try:
        receive_hello()
    except KeyboardInterrupt:
        print("Receiver stopped.")
