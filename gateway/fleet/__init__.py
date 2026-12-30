"""Work on the user's other machines.

``hub`` runs in the gateway and keeps the records; ``client`` is what the rest of Pantheon calls. ``helper``,
``supervisor``, ``metrics`` and ``wire`` are copied to each machine by ``install`` and run there on the stock
``python3`` (3.9 on a Mac), so those four import only the standard library, ``websockets`` and each other."""
